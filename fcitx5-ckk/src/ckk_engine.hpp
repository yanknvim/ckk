#ifndef CKK_ENGINE_HPP
#define CKK_ENGINE_HPP

#include <memory>
#include <string>

#include <fcitx-utils/event.h>
#include <fcitx-utils/eventloopinterface.h>
#include <fcitx/addonfactory.h>
#include <fcitx/addoninstance.h>
#include <fcitx/addonmanager.h>
#include <fcitx/inputcontextproperty.h>
#include <fcitx/inputmethodengine.h>
#include <fcitx/instance.h>

#include "ckk_client.hpp"

namespace ckk {

class CkkEngine;

class CkkState : public fcitx::InputContextProperty {
public:
    CkkState(CkkEngine *engine, fcitx::InputContext *ic);
    ~CkkState() override;

    const std::string &sessionId() const { return sessionId_; }
    const std::string &modeLabel() const { return modeLabel_; }
    void setModeLabel(std::string label) { modeLabel_ = std::move(label); }

    void schedulePreview(uint64_t delayMs);
    void cancelPreview();

private:
    CkkEngine *engine_;
    fcitx::InputContext *ic_;
    std::string sessionId_;
    std::string modeLabel_ = "あ";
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
    std::string subModeLabelImpl(const fcitx::InputMethodEntry &entry,
                                 fcitx::InputContext &inputContext) override;

    void triggerPreview(fcitx::InputContext *ic);
    void selectCandidate(fcitx::InputContext *ic, int index);
    void dropSession(const std::string &sessionId);

private:
    void applyOutput(fcitx::InputContext *ic, CkkState *state,
                     const nlohmann::json &output);
    static void extractSurrounding(fcitx::InputContext *ic,
                                   nlohmann::json &req);
    static nlohmann::json encodeKey(const fcitx::Key &key);

    fcitx::Instance *instance_;
    CkkClient client_;
    fcitx::FactoryFor<CkkState> factory_;
    uint64_t nextSessionSeq_ = 1;
};

class CkkFactory : public fcitx::AddonFactory {
public:
    fcitx::AddonInstance *create(fcitx::AddonManager *manager) override {
        return new CkkEngine(manager->instance());
    }
};

} // namespace ckk

#endif // CKK_ENGINE_HPP
