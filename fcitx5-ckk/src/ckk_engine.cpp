#include "ckk_engine.hpp"

#include <fcitx-utils/key.h>
#include <fcitx-utils/keysym.h>
#include <fcitx-utils/utf8.h>
#include <fcitx/candidatelist.h>
#include <fcitx/inputcontext.h>
#include <fcitx/inputpanel.h>
#include <fcitx/surroundingtext.h>
#include <fcitx/text.h>

namespace ckk {

namespace {

class CkkCandidateWord : public fcitx::CandidateWord {
public:
    CkkCandidateWord(CkkEngine *engine, int index, std::string text,
                     std::string annotation)
        : engine_(engine), index_(index) {
        fcitx::Text display;
        display.append(text);
        if (!annotation.empty()) {
            display.append(" [" + annotation + "]");
        }
        setText(display);
    }

    void select(fcitx::InputContext *inputContext) const override {
        engine_->selectCandidate(inputContext, index_);
    }

private:
    CkkEngine *engine_;
    int index_;
};

std::string modeToLabel(const std::string &mode) {
    if (mode == "Katakana") return "ア";
    if (mode == "HalfWidthKatakana") return "ｱ";
    if (mode == "Latin") return "A";
    return "あ";
}

} // namespace

CkkState::CkkState(CkkEngine *engine, fcitx::InputContext *ic)
    : engine_(engine), ic_(ic) {
    static uint64_t counter = 1;
    sessionId_ = "ic-" + std::to_string(counter++);
}

CkkState::~CkkState() {
    cancelPreview();
    engine_->dropSession(sessionId_);
}

void CkkState::schedulePreview(uint64_t delayMs) {
    cancelPreview();
    uint64_t target = fcitx::now(CLOCK_MONOTONIC) + delayMs * 1000;
    previewTimer_ = engine_->instance()->eventLoop().addTimeEvent(
        CLOCK_MONOTONIC, target, 0,
        [this](fcitx::EventSourceTime *, uint64_t) {
            previewTimer_.reset();
            engine_->triggerPreview(ic_);
            return true;
        });
}

void CkkState::cancelPreview() { previewTimer_.reset(); }

CkkEngine::CkkEngine(fcitx::Instance *instance)
    : instance_(instance),
      factory_([this](fcitx::InputContext &ic) {
          return new CkkState(this, &ic);
      }) {
    instance_->inputContextManager().registerProperty("ckkState", &factory_);
}

void CkkEngine::activate(const fcitx::InputMethodEntry &,
                         fcitx::InputContextEvent &) {}

void CkkEngine::deactivate(const fcitx::InputMethodEntry &entry,
                           fcitx::InputContextEvent &event) {
    reset(entry, event);
}

void CkkEngine::reset(const fcitx::InputMethodEntry &,
                      fcitx::InputContextEvent &event) {
    auto *ic = event.inputContext();
    auto *state = ic->propertyFor(&factory_);
    state->cancelPreview();

    client_.request(nlohmann::json{
        {"op", "reset"},
        {"session", state->sessionId()},
    });

    ic->inputPanel().reset();
    ic->updatePreedit();
    ic->updateUserInterface(fcitx::UserInterfaceComponent::InputPanel);
}

std::string CkkEngine::subModeLabelImpl(const fcitx::InputMethodEntry &,
                                        fcitx::InputContext &inputContext) {
    auto *state = inputContext.propertyFor(&factory_);
    return state->modeLabel();
}

void CkkEngine::dropSession(const std::string &sessionId) {
    client_.request(nlohmann::json{
        {"op", "drop_session"},
        {"session", sessionId},
    });
}

void CkkEngine::extractSurrounding(fcitx::InputContext *ic,
                                   nlohmann::json &req) {
    if (!ic->capabilityFlags().test(fcitx::CapabilityFlag::SurroundingText)) {
        return;
    }
    const auto &st = ic->surroundingText();
    if (!st.isValid()) {
        return;
    }
    const std::string &full = st.text();
    unsigned int cursorChar = st.cursor();

    size_t bytePos = 0;
    unsigned int seen = 0;
    const char *ptr = full.data();
    const char *end = full.data() + full.size();
    while (ptr < end && seen < cursorChar) {
        uint32_t cp = 0;
        const char *next = fcitx::utf8::getNextChar(ptr, end, &cp);
        if (!next || next == ptr) break;
        bytePos += static_cast<size_t>(next - ptr);
        ptr = next;
        seen++;
    }

    req["left"] = full.substr(0, bytePos);
    req["right"] = full.substr(bytePos);
}

nlohmann::json CkkEngine::encodeKey(const fcitx::Key &key) {
    auto sym = key.sym();
    switch (sym) {
    case FcitxKey_space:
        return "Space";
    case FcitxKey_Return:
    case FcitxKey_KP_Enter:
        return "Enter";
    case FcitxKey_Tab:
        return "Tab";
    case FcitxKey_BackSpace:
        return "Backspace";
    case FcitxKey_Escape:
        return "Escape";
    case FcitxKey_Up:
        return "Up";
    case FcitxKey_Down:
        return "Down";
    case FcitxKey_Left:
        return "Left";
    case FcitxKey_Right:
        return "Right";
    default:
        break;
    }

    uint32_t unicode = fcitx::Key::keySymToUnicode(sym);
    if (unicode >= 0x20 && unicode <= 0x7E) {
        std::string s(1, static_cast<char>(unicode));
        return nlohmann::json{{"Char", s}};
    }
    return nlohmann::json{{"Other", key.toString()}};
}

void CkkEngine::keyEvent(const fcitx::InputMethodEntry &,
                         fcitx::KeyEvent &keyEvent) {
    if (keyEvent.isRelease()) {
        return;
    }

    auto rawKey = keyEvent.rawKey();
    if (rawKey.isModifier()) {
        return;
    }

    auto *ic = keyEvent.inputContext();
    auto *state = ic->propertyFor(&factory_);
    state->cancelPreview();

    auto states = rawKey.states();
    bool shift = states.test(fcitx::KeyState::Shift);
    bool ctrl = states.test(fcitx::KeyState::Ctrl);
    bool alt = states.test(fcitx::KeyState::Alt) ||
               states.test(fcitx::KeyState::Super);

    nlohmann::json req = {
        {"op", "key"},
        {"session", state->sessionId()},
        {"key", encodeKey(rawKey)},
        {"shift", shift},
        {"ctrl", ctrl},
        {"alt", alt},
    };
    extractSurrounding(ic, req);

    auto resp = client_.request(req);
    if (!resp || !resp->value("ok", false) || !resp->contains("output")) {
        // Safe fallback: daemon unavailable -> pass key through untouched so typing never breaks.
        return;
    }

    const auto &output = (*resp)["output"];
    if (output.value("consumed", false)) {
        keyEvent.filterAndAccept();
    }
    applyOutput(ic, state, output);
}

void CkkEngine::triggerPreview(fcitx::InputContext *ic) {
    auto *state = ic->propertyFor(&factory_);
    nlohmann::json req = {
        {"op", "preview"},
        {"session", state->sessionId()},
    };
    extractSurrounding(ic, req);

    auto resp = client_.request(req);
    if (!resp || !resp->value("ok", false) || !resp->contains("output")) {
        return;
    }
    applyOutput(ic, state, (*resp)["output"]);
}

void CkkEngine::selectCandidate(fcitx::InputContext *ic, int index) {
    auto *state = ic->propertyFor(&factory_);
    state->cancelPreview();
    auto resp = client_.request(nlohmann::json{
        {"op", "select"},
        {"session", state->sessionId()},
        {"index", index},
    });
    if (!resp || !resp->value("ok", false) || !resp->contains("output")) {
        return;
    }
    applyOutput(ic, state, (*resp)["output"]);
}

void CkkEngine::applyOutput(fcitx::InputContext *ic, CkkState *state,
                            const nlohmann::json &output) {
    if (output.contains("mode") && output["mode"].is_string()) {
        std::string newLabel = modeToLabel(output["mode"].get<std::string>());
        if (newLabel != state->modeLabel()) {
            state->setModeLabel(newLabel);
            ic->updateUserInterface(fcitx::UserInterfaceComponent::StatusArea);
        }
    }

    if (output.contains("commit") && output["commit"].is_string()) {
        std::string commit = output["commit"].get<std::string>();
        if (!commit.empty()) {
            ic->commitString(commit);
        }
    }

    auto &panel = ic->inputPanel();
    panel.reset();

    if (output.contains("preedit") && output["preedit"].is_object()) {
        const auto &pe = output["preedit"];
        std::string text = pe.value("text", std::string());
        int cursor = pe.value("cursor_bytes", static_cast<int>(text.size()));
        if (!text.empty()) {
            fcitx::Text preedit;
            preedit.append(text, fcitx::TextFormatFlag::Underline);
            preedit.setCursor(cursor);
            if (ic->capabilityFlags().test(fcitx::CapabilityFlag::Preedit)) {
                panel.setClientPreedit(preedit);
            } else {
                panel.setPreedit(preedit);
            }
        }
    }

    if (output.contains("candidates") && output["candidates"].is_object()) {
        const auto &cands = output["candidates"];
        if (cands.contains("items") && cands["items"].is_array() &&
            !cands["items"].empty()) {
            auto list = std::make_unique<fcitx::CommonCandidateList>();
            list->setPageSize(9);
            list->setLayoutHint(fcitx::CandidateLayoutHint::Vertical);

            int idx = 0;
            for (const auto &item : cands["items"]) {
                std::string surface = item.value("surface", std::string());
                std::string ann;
                if (item.contains("annotation") && item["annotation"].is_string()) {
                    ann = item["annotation"].get<std::string>();
                }
                list->append<CkkCandidateWord>(this, idx, surface, ann);
                idx++;
            }

            int selected = cands.value("selected", 0);
            if (selected >= 0 && selected < idx) {
                list->setCursorIndex(selected);
            }
            panel.setCandidateList(std::move(list));
        }
    }

    ic->updatePreedit();
    ic->updateUserInterface(fcitx::UserInterfaceComponent::InputPanel);

    if (output.value("preview_needed", false)) {
        state->schedulePreview(client_.previewDebounceMs());
    }
}

} // namespace ckk

FCITX_ADDON_FACTORY(ckk::CkkFactory)
