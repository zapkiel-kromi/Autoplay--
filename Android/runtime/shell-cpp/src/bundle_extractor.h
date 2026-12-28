#pragma once

#include <cstddef>
#include <string>

struct SelfBundleInfo {
    bool hasBundle = false;
    std::string abi;
    std::string extractDir;
    std::string dexPath;
    std::string uiHostApkPath;
    std::string entryPath;
    size_t totalFiles = 0;
    size_t extractedFiles = 0;
    size_t cachedFiles = 0;
};

/**
 * 检测当前 ELF 二进制 (/proc/self/exe) 尾部是否附带 APBK0001 自解压包。
 * 若存在，则自动按 CRC32 增量校验并释放 dex、autoplay-uihost.apk、选中 .so 与项目文件到
 * /data/local/tmp/autoplay/ 目录下。
 */
bool extractSelfBundle(SelfBundleInfo& outInfo, std::string& outError);
