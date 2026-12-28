#pragma once

#include <cstdint>
#include <random>
#include <vector>

namespace autoplay {

struct TouchPointSample {
    double x = 0.0;
    double y = 0.0;
    int major = 40;      // 接触长轴（指腹接触面积模拟，范围 0..255）
    int minor = 32;      // 接触短轴（范围 0..255）
    int pressure = 128;  // 压力值（范围 0..255）
    int64_t offsetUs = 0; // 相对起始时间的微秒偏移
};

/**
 * 拟人触摸物理模型生成器：
 *  - 高斯分布按压时长 + 亚像素级按压微抖动
 *  - Minimum-Jerk (五次多项式 S 曲线) 速度剖面 + 三阶随机贝塞尔弧线
 *  - 连续低频平滑手部微颤（非锯齿白噪声）
 *  - 真实指腹接触面积 (major/minor) 与压力爬升-保持-衰减曲线
 *  - 贴合 120Hz (~8.3ms) 触控 IC 采样频率并附带真实时钟微抖动
 */
class HumanMotionModel {
public:
    HumanMotionModel();

    /** 逻辑坐标 (带屏幕旋转) -> 自然物理竖屏坐标（保留亚像素浮点精度） */
    static void mapLogicalToNatural(
            double lx, double ly,
            int screenW, int screenH, int rotation,
            double& outNx, double& outNy,
            int& outNatW, int& outNatH
    );

    /** 生成拟人单击采样序列（含按下爬升、1~3 帧亚像素微颤、抬起前衰减） */
    std::vector<TouchPointSample> generateClick(int x, int y);

    /** 生成拟人长按采样序列（按压期间维持自然微抖动和呼吸压力） */
    std::vector<TouchPointSample> generateLongClick(int x, int y, int durationMs);

    /** 生成平滑直线滑动序列（带物理加减速与微小接触波动） */
    std::vector<TouchPointSample> generateLinearSwipe(int x1, int y1, int x2, int y2, int durationMs);

    /** 生成高拟真三阶贝塞尔曲线滑动序列（自适应弧度 + Minimum-Jerk + 连续平滑微颤） */
    std::vector<TouchPointSample> generateBezierSwipe(int x1, int y1, int x2, int y2, int durationMs);

    /** 为单次手动 down/move 生成自然指腹物理参数 */
    void sampleFingerPhysics(double phase, int& outMajor, int& outMinor, int& outPressure);

    /** 为单点添加轻微亚像素级自然偏移（消除整数 .00 坐标特征） */
    void applySubpixelJitter(double& x, double& y, double sigmaPx = 0.45);

private:
    double randUniform(double lo, double hi);
    double randNormal(double mean, double stddev);
    int clampInt(int v, int lo, int hi);

    std::mt19937_64 rng_;
};

} // namespace autoplay
