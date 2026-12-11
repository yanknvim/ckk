#ifndef CKK_CLIENT_HPP
#define CKK_CLIENT_HPP

#include <chrono>
#include <cstdint>
#include <optional>
#include <string>

#include <nlohmann/json.hpp>

namespace ckk {

class CkkClient {
public:
    CkkClient();
    ~CkkClient();

    CkkClient(const CkkClient &) = delete;
    CkkClient &operator=(const CkkClient &) = delete;

    std::optional<nlohmann::json> request(const nlohmann::json &req);
    uint64_t previewDebounceMs() const { return previewDebounceMs_; }

private:
    bool ensureConnected();
    bool tryConnect();
    void syncConfig();
    void trySpawnDaemon();
    void disconnect();
    static std::string socketPath();

    int fd_ = -1;
    std::string readBuf_;
    uint64_t previewDebounceMs_ = 40;
    std::chrono::steady_clock::time_point lastSpawnAttempt_{};
    bool hasAttemptedSpawn_ = false;
};

} // namespace ckk

#endif // CKK_CLIENT_HPP
