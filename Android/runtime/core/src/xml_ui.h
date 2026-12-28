#pragma once

#include "mini_json.h"

#include <map>
#include <string>
#include <vector>

namespace ap {

struct XmlLayoutBuildResult {
    std::string layoutName;
    bool defaultShowBottom = true;
    bool defaultShowTitle = true;
    bool hasDefaultX = false;
    bool hasDefaultY = false;
    int defaultX = 0;
    int defaultY = 0;

    // 供前端语言自动路由 bind() 与回调清理
    std::map<std::string, std::string> widgets; // id -> widgetType
    // XML 中直接声明的内联事件属性 (onClick / onChange / onClose / onBack)
    std::map<std::string, std::string> inlineClicks;
    std::map<std::string, std::string> inlineChanges;
    std::string inlineOnClose;
    std::string inlineOnBack;

    // 最终可直接发给 DEX NUI_FLAT_BATCH 的命令列表
    JsonVal batchCommands = JsonVal::makeArr();
};

bool compileUiXmlString(const std::string& xmlText,
                        const std::string& overrideLayoutName,
                        const std::string& fallbackName,
                        XmlLayoutBuildResult& out,
                        std::string& outErr);

bool compileUiXmlFile(const std::string& pathOrName,
                      const std::string& overrideLayoutName,
                      XmlLayoutBuildResult& out,
                      std::string& outErr);

} // namespace ap
