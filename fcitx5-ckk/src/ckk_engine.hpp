#ifndef CKK_ENGINE_HPP
#define CKK_ENGINE_HPP

#include <memory>
#include <string>
#include <vector>

#include <fcitx-utils/event.h>
#include <fcitx-utils/eventloopinterface.h>
#include <fcitx/action.h>
#include <fcitx/addonfactory.h>
#include <fcitx/addoninstance.h>
#include <fcitx/addonmanager.h>
#include <fcitx/inputcontextproperty.h>
#include <fcitx/inputmethodengine.h>
#include <fcitx/instance.h>
#include <fcitx/menu.h>

#include "ckk_client.hpp"

namespace ckk {

class CkkEngine;

enum class CkkMode {
    Hiragana,
    Katakana,
    HalfWidthKatakana,
    Latin,
    FullWidthLatin,
};

class CkkState : public fcitx::InputContextProperty {
public:
    CkkState(CkkEngine *engine, fcitx::InputContext *ic);
    ~CkkState() override;

    const std::string &sessionId() const { return sessionId_; }
    CkkMode mode() const { return mode_; }
    void setMode(CkkMode mode) { mode_ = mode; }

    void schedulePreview(uint64_t delayMs);
    void cancelPreview();

private:
    CkkEngine *engine_;
    fcitx::InputContext *ic_;
    std::string sessionId_;
    CkkMode mode_ = CkkMode::Hiragana;
    std::unique_ptr<fcitx::EventSourceTime> previewTimer_;
};

class CkkEngine : public fcitx::InputMethodEngineV2 {
public:
    explicit CkkEngine(fcitx::Instance *instance);
    ~CkkEngine() override = default;

    fcitx::Instance *instance() const { return instance_; }

    void activate(const fcitx::InputMethodEntry &entry,
                  fcitx::InputContextEvent &event) override;
    void deactivate(const fcitx::InputMethodEntry &entry,
                    fcitx::InputContextEvent &event) override;
    void keyEvent(const fcitx::InputMethodEntry &entry,
                  fcitx::KeyEvent &keyEvent) override;
    void reset(const fcitx::InputMethodEntry &entry,
               fcitx::InputContextEvent &event) override;
    std::string subMode(const fcitx::InputMethodEntry &entry,
                        fcitx::InputContext &inputContext) override;
    std::string subModeIconImpl(const fcitx::InputMethodEntry &entry,
                                fcitx::InputContext &inputContext) override;
    std::string subModeLabelImpl(const fcitx::InputMethodEntry &entry,
                                 fcitx::InputContext &inputContext) override;

    CkkMode modeFor(fcitx::InputContext *ic) const;
    void setMode(fcitx::InputContext *ic, CkkMode mode);
    void triggerPreview(fcitx::InputContext *ic);
    void selectCandidate(fcitx::InputContext *ic, int index);
    void dropSession(const std::string &sessionId);

private:
    void updateModeUI(fcitx::InputContext *ic);
    void applyOutput(fcitx::InputContext *ic, CkkState *state,
                     const nlohmann::json &output);
    static void extractSurrounding(fcitx::InputContext *ic,
                                   nlohmann::json &req);
    static nlohmann::json encodeKey(const fcitx::Key &key);

    fcitx::Instance *instance_;
    CkkClient client_;
    fcitx::FactoryFor<CkkState> factory_;
    std::unique_ptr<fcitx::Menu> modeMenu_;
    std::vector<std::unique_ptr<fcitx::Action>> modeSubActions_;
    std::unique_ptr<fcitx::Action> modeAction_;
};

class CkkFactory : public fcitx::AddonFactory {
public:
    fcitx::AddonInstance *create(fcitx::AddonManager *manager) override {
        return new CkkEngine(manager->instance());
    }
};

} // namespace ckk

#endif // CKK_ENGINE_HPP
