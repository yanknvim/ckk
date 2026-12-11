#include "ckk_client.hpp"

#include <cerrno>
#include <cstdlib>
#include <cstring>
#include <fcntl.h>
#include <sys/socket.h>
#include <sys/time.h>
#include <sys/types.h>
#include <sys/un.h>
#include <sys/wait.h>
#include <thread>
#include <unistd.h>

namespace ckk {

CkkClient::CkkClient() = default;

CkkClient::~CkkClient() { disconnect(); }

std::string CkkClient::socketPath() {
    if (const char *env = std::getenv("CKK_SOCKET"); env && env[0]) {
        return std::string(env);
    }
    if (const char *xdg = std::getenv("XDG_RUNTIME_DIR"); xdg && xdg[0]) {
        return std::string(xdg) + "/ckkd.sock";
    }
    return "/tmp/ckk-" + std::to_string(::geteuid()) + "/ckkd.sock";
}

void CkkClient::disconnect() {
    if (fd_ >= 0) {
        ::close(fd_);
        fd_ = -1;
    }
    readBuf_.clear();
}

bool CkkClient::tryConnect() {
    disconnect();

    int fd = ::socket(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0);
    if (fd < 0) {
        return false;
    }

    struct timeval tv;
    tv.tv_sec = 0;
    tv.tv_usec = 400000; // 400ms safety timeout so IME never freezes
    ::setsockopt(fd, SOL_SOCKET, SO_RCVTIMEO, &tv, sizeof(tv));
    ::setsockopt(fd, SOL_SOCKET, SO_SNDTIMEO, &tv, sizeof(tv));

    std::string path = socketPath();
    struct sockaddr_un addr;
    std::memset(&addr, 0, sizeof(addr));
    addr.sun_family = AF_UNIX;
    if (path.size() >= sizeof(addr.sun_path)) {
        ::close(fd);
        return false;
    }
    std::strncpy(addr.sun_path, path.c_str(), sizeof(addr.sun_path) - 1);

    if (::connect(fd, reinterpret_cast<struct sockaddr *>(&addr), sizeof(addr)) != 0) {
        ::close(fd);
        return false;
    }

    fd_ = fd;
    return true;
}

void CkkClient::trySpawnDaemon() {
    auto now = std::chrono::steady_clock::now();
    if (hasAttemptedSpawn_ &&
        std::chrono::duration_cast<std::chrono::seconds>(now - lastSpawnAttempt_).count() < 5) {
        return;
    }
    hasAttemptedSpawn_ = true;
    lastSpawnAttempt_ = now;

    pid_t pid = ::fork();
    if (pid == 0) {
        // Double-fork to avoid zombies under fcitx5.
        ::setsid();
        pid_t pid2 = ::fork();
        if (pid2 == 0) {
            int devnull = ::open("/dev/null", O_RDWR);
            if (devnull >= 0) {
                ::dup2(devnull, STDIN_FILENO);
                ::dup2(devnull, STDOUT_FILENO);
                ::dup2(devnull, STDERR_FILENO);
                if (devnull > 2) ::close(devnull);
            }
            const char *bin = std::getenv("CKKD_BIN");
            if (bin && bin[0]) {
                ::execlp(bin, bin, static_cast<char *>(nullptr));
            }
#ifdef CKKD_DEFAULT_BIN
            ::execl(CKKD_DEFAULT_BIN, CKKD_DEFAULT_BIN, static_cast<char *>(nullptr));
#endif
            ::execlp("ckkd", "ckkd", static_cast<char *>(nullptr));
            ::_exit(127);
        }
        ::_exit(0);
    } else if (pid > 0) {
        // Reap the intermediate child so fcitx5 never accumulates zombies.
        int status = 0;
        while (::waitpid(pid, &status, 0) < 0 && errno == EINTR) {
        }
    }
}

void CkkClient::syncConfig() {
    auto ping = request(nlohmann::json{{"op", "ping"}});
    if (ping && ping->contains("preview_debounce_ms")) {
        previewDebounceMs_ = (*ping)["preview_debounce_ms"].get<uint64_t>();
    }
}

bool CkkClient::ensureConnected() {
    if (fd_ >= 0) {
        return true;
    }
    if (tryConnect()) {
        syncConfig();
        return fd_ >= 0;
    }

    // Auto-spawn ckkd on demand and retry briefly.
    trySpawnDaemon();
    for (int attempt = 0; attempt < 5; ++attempt) {
        std::this_thread::sleep_for(std::chrono::milliseconds(40));
        if (tryConnect()) {
            syncConfig();
            return fd_ >= 0;
        }
    }
    return false;
}

std::optional<nlohmann::json> CkkClient::request(const nlohmann::json &req) {
    if (fd_ < 0 && !ensureConnected()) {
        return std::nullopt;
    }

    std::string payload = req.dump();
    payload.push_back('\n');

    size_t sent = 0;
    while (sent < payload.size()) {
        ssize_t n = ::send(fd_, payload.data() + sent, payload.size() - sent, MSG_NOSIGNAL);
        if (n < 0 && errno == EINTR) {
            continue;
        }
        if (n <= 0) {
            disconnect();
            return std::nullopt;
        }
        sent += static_cast<size_t>(n);
    }

    char chunk[4096];
    while (true) {
        auto nl = readBuf_.find('\n');
        if (nl != std::string::npos) {
            std::string line = readBuf_.substr(0, nl);
            readBuf_.erase(0, nl + 1);
            try {
                return nlohmann::json::parse(line);
            } catch (...) {
                return std::nullopt;
            }
        }
        if (readBuf_.size() > 1024 * 1024) {
            disconnect();
            return std::nullopt;
        }
        ssize_t n = ::recv(fd_, chunk, sizeof(chunk), 0);
        if (n < 0 && errno == EINTR) {
            continue;
        }
        if (n <= 0) {
            disconnect();
            return std::nullopt;
        }
        readBuf_.append(chunk, static_cast<size_t>(n));
    }
}

} // namespace ckk
