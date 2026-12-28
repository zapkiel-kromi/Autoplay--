#include "human_motion.h"

#include <algorithm>
#include <chrono>
#include <cmath>

namespace autoplay {

namespace {
constexpr double kPi = 3.14159265358979323846;

// Minimum-Jerk 五次多项式 S 曲线：f(0)=0, f(1)=1, 一阶/二阶导数在首尾均为 0，最符合人体生物力学
double minimumJerk(double u) {
    double u2 = u * u;
    double u3 = u2 * u;
    return u3 * (10.0 + u * (-15.0 + 6.0 * u));
}
} // namespace

HumanMotionModel::HumanMotionModel() {
    auto seed = static_cast<uint64_t>(
            std::chrono::high_resolution_clock::now().time_since_epoch().count()
    );
    seed ^= reinterpret_cast<uintptr_t>(this);
    rng_.seed(seed);
}

void HumanMotionModel::mapLogicalToNatural(
        double lx, double ly,
        int screenW, int screenH, int rotation,
        double& outNx, double& outNy,
        int& outNatW, int& outNatH
) {
    int rot = ((rotation % 360) + 360) % 360;
    if (rot == 90) {
        // 逆时针旋转 90°（常见横屏）：逻辑宽=物理高，逻辑高=物理宽
        outNatW = screenH;
        outNatH = screenW;
        outNx = static_cast<double>(outNatW - 1) - ly;
        outNy = lx;
    } else if (rot == 180) {
        outNatW = screenW;
        outNatH = screenH;
        outNx = static_cast<double>(outNatW - 1) - lx;
        outNy = static_cast<double>(outNatH - 1) - ly;
    } else if (rot == 270) {
        outNatW = screenH;
        outNatH = screenW;
        outNx = ly;
        outNy = static_cast<double>(outNatH - 1) - lx;
    } else {
        outNatW = screenW;
        outNatH = screenH;
        outNx = lx;
        outNy = ly;
    }

    if (outNatW < 1) outNatW = 1;
    if (outNatH < 1) outNatH = 1;
    outNx = std::max(0.0, std::min(static_cast<double>(outNatW - 1), outNx));
    outNy = std::max(0.0, std::min(static_cast<double>(outNatH - 1), outNy));
}

void HumanMotionModel::sampleFingerPhysics(double phase, int& outMajor, int& outMinor, int& outPressure) {
    // 模拟真实指腹从轻触 -> 压实 -> 抬起收缩的包络
    double env = 1.0;
    if (phase < 0.15) {
        env = 0.65 + (phase / 0.15) * 0.35;
    } else if (phase > 0.85) {
        env = 0.60 + ((1.0 - phase) / 0.15) * 0.40;
    }
    double baseMajor = randNormal(44.0, 4.0) * env;
    double baseMinor = baseMajor * randUniform(0.76, 0.92);
    double basePress = randNormal(135.0, 14.0) * env;

    outMajor = clampInt(static_cast<int>(std::lround(baseMajor)), 12, 220);
    outMinor = clampInt(static_cast<int>(std::lround(baseMinor)), 10, outMajor);
    outPressure = clampInt(static_cast<int>(std::lround(basePress)), 25, 245);
}

void HumanMotionModel::applySubpixelJitter(double& x, double& y, double sigmaPx) {
    x += randNormal(0.0, sigmaPx);
    y += randNormal(0.0, sigmaPx);
}

std::vector<TouchPointSample> HumanMotionModel::generateClick(int x, int y) {
    // 真人单击按压时长服从近似正态分布 (均值 ~68ms, 限幅 42..118ms)
    int durationMs = clampInt(static_cast<int>(std::lround(randNormal(68.0, 16.0))), 42, 118);
    int frames = clampInt(durationMs / 16, 2, 6);

    double curX = static_cast<double>(x) + randNormal(0.0, 0.6);
    double curY = static_cast<double>(y) + randNormal(0.0, 0.6);
    double driftX = randNormal(0.0, 1.1);
    double driftY = randNormal(0.0, 1.1);

    std::vector<TouchPointSample> seq;
    seq.reserve(static_cast<size_t>(frames + 1));

    for (int i = 0; i <= frames; ++i) {
        double p = static_cast<double>(i) / static_cast<double>(frames);
        TouchPointSample s;
        s.x = curX + driftX * p + randNormal(0.0, 0.25);
        s.y = curY + driftY * p + randNormal(0.0, 0.25);
        sampleFingerPhysics(p, s.major, s.minor, s.pressure);
        int64_t jitterUs = (i == 0 || i == frames) ? 0 : static_cast<int64_t>(randUniform(-900.0, 900.0));
        s.offsetUs = static_cast<int64_t>(durationMs * 1000.0 * p) + jitterUs;
        if (s.offsetUs < 0) s.offsetUs = 0;
        seq.push_back(s);
    }
    return seq;
}

std::vector<TouchPointSample> HumanMotionModel::generateLongClick(int x, int y, int durationMs) {
    int safeMs = std::max(80, durationMs);
    // 长按期间每 ~45ms 发一次轻微呼吸微抖动，避免长时间静止完全无帧
    int frames = clampInt(safeMs / 45, 3, 80);

    double baseX = static_cast<double>(x) + randNormal(0.0, 0.5);
    double baseY = static_cast<double>(y) + randNormal(0.0, 0.5);
    double phaseOff = randUniform(0.0, 2.0 * kPi);

    std::vector<TouchPointSample> seq;
    seq.reserve(static_cast<size_t>(frames + 1));
    for (int i = 0; i <= frames; ++i) {
        double p = static_cast<double>(i) / static_cast<double>(frames);
        TouchPointSample s;
        s.x = baseX + 0.7 * std::sin(p * 3.0 * kPi + phaseOff) + randNormal(0.0, 0.2);
        s.y = baseY + 0.7 * std::cos(p * 2.5 * kPi + phaseOff) + randNormal(0.0, 0.2);
        sampleFingerPhysics(p, s.major, s.minor, s.pressure);
        s.offsetUs = static_cast<int64_t>(safeMs * 1000.0 * p);
        seq.push_back(s);
    }
    return seq;
}

std::vector<TouchPointSample> HumanMotionModel::generateLinearSwipe(
        int x1, int y1, int x2, int y2, int durationMs
) {
    int safeMs = std::max(25, durationMs);
    // 贴合 120Hz (~8.33ms) 触控采样率
    int steps = clampInt(static_cast<int>(std::lround(safeMs / 8.5)), 4, 260);

    double sx = static_cast<double>(x1) + randNormal(0.0, 0.4);
    double sy = static_cast<double>(y1) + randNormal(0.0, 0.4);
    double ex = static_cast<double>(x2) + randNormal(0.0, 0.4);
    double ey = static_cast<double>(y2) + randNormal(0.0, 0.4);

    std::vector<TouchPointSample> seq;
    seq.reserve(static_cast<size_t>(steps + 1));
    int64_t prevUs = 0;

    for (int i = 0; i <= steps; ++i) {
        double u = static_cast<double>(i) / static_cast<double>(steps);
        // 轻微平滑过渡，兼顾直线精度与自然手感
        double t = 0.65 * u + 0.35 * minimumJerk(u);

        TouchPointSample s;
        s.x = sx + (ex - sx) * t;
        s.y = sy + (ey - sy) * t;
        if (i > 0 && i < steps) {
            double env = std::sin(kPi * u);
            s.x += randNormal(0.0, 0.35) * env;
            s.y += randNormal(0.0, 0.35) * env;
        }
        sampleFingerPhysics(u, s.major, s.minor, s.pressure);

        int64_t targetUs = static_cast<int64_t>(safeMs * 1000.0 * u);
        if (i > 0 && i < steps) {
            targetUs += static_cast<int64_t>(randUniform(-700.0, 700.0));
        }
        if (targetUs < prevUs + 1000 && i > 0) targetUs = prevUs + 1000;
        prevUs = targetUs;
        s.offsetUs = targetUs;
        seq.push_back(s);
    }
    return seq;
}

std::vector<TouchPointSample> HumanMotionModel::generateBezierSwipe(
        int x1, int y1, int x2, int y2, int durationMs
) {
    int safeMs = std::max(30, durationMs);
    int steps = clampInt(static_cast<int>(std::lround(safeMs / 8.5)), 6, 300);

    double sx = static_cast<double>(x1) + randNormal(0.0, 0.5);
    double sy = static_cast<double>(y1) + randNormal(0.0, 0.5);
    double ex = static_cast<double>(x2) + randNormal(0.0, 0.5);
    double ey = static_cast<double>(y2) + randNormal(0.0, 0.5);

    double dx = ex - sx;
    double dy = ey - sy;
    double dist = std::hypot(dx, dy);
    double nx = dist > 1e-3 ? (-dy / dist) : 0.0;
    double ny = dist > 1e-3 ? (dx / dist) : 0.0;

    // 随机弧度侧向偏移 + 非对称控制点比例
    double side = (randUniform(0.0, 1.0) < 0.5) ? 1.0 : -1.0;
    double maxArc = std::min(95.0, std::max(10.0, dist * 0.17));
    double off1 = side * maxArc * randUniform(0.42, 1.0);
    double off2 = side * maxArc * randUniform(0.20, 0.82);
    double t1 = randUniform(0.22, 0.38);
    double t2 = randUniform(0.62, 0.79);

    double cx1 = sx + dx * t1 + nx * off1;
    double cy1 = sy + dy * t1 + ny * off1;
    double cx2 = sx + dx * t2 + nx * off2;
    double cy2 = sy + dy * t2 + ny * off2;

    // 连续低频平滑微颤相位（避免不自然的锯齿跳动）
    double tremorFreq = randUniform(2.0, 4.5);
    double tremorPhase = randUniform(0.0, 2.0 * kPi);
    double tremorAmp = std::min(2.2, std::max(0.4, dist * 0.003));

    std::vector<TouchPointSample> seq;
    seq.reserve(static_cast<size_t>(steps + 1));
    int64_t prevUs = 0;

    for (int i = 0; i <= steps; ++i) {
        double u = static_cast<double>(i) / static_cast<double>(steps);
        // 80% Minimum-Jerk + 20% 线性，既保留柔和加减速又有自然惯性
        double t = 0.80 * minimumJerk(u) + 0.20 * u;
        double omt = 1.0 - t;

        double b0 = omt * omt * omt;
        double b1 = 3.0 * omt * omt * t;
        double b2 = 3.0 * omt * t * t;
        double b3 = t * t * t;

        double px = b0 * sx + b1 * cx1 + b2 * cx2 + b3 * ex;
        double py = b0 * sy + b1 * cy1 + b2 * cy2 + b3 * ey;

        if (i > 0 && i < steps) {
            double env = std::sin(kPi * u);
            double wave = std::sin(u * tremorFreq * kPi + tremorPhase) * tremorAmp * env;
            px += nx * wave + randNormal(0.0, 0.28) * env;
            py += ny * wave + randNormal(0.0, 0.28) * env;
        }

        TouchPointSample s;
        s.x = px;
        s.y = py;
        sampleFingerPhysics(u, s.major, s.minor, s.pressure);

        int64_t targetUs = static_cast<int64_t>(safeMs * 1000.0 * u);
        if (i > 0 && i < steps) {
            targetUs += static_cast<int64_t>(randUniform(-850.0, 850.0));
        }
        if (targetUs < prevUs + 1000 && i > 0) targetUs = prevUs + 1000;
        prevUs = targetUs;
        s.offsetUs = targetUs;
        seq.push_back(s);
    }
    return seq;
}

double HumanMotionModel::randUniform(double lo, double hi) {
    std::uniform_real_distribution<double> dist(lo, hi);
    return dist(rng_);
}

double HumanMotionModel::randNormal(double mean, double stddev) {
    std::normal_distribution<double> dist(mean, stddev);
    return dist(rng_);
}

int HumanMotionModel::clampInt(int v, int lo, int hi) {
    return std::max(lo, std::min(hi, v));
}

} // namespace autoplay
