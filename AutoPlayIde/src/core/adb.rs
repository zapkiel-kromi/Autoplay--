use crate::core::state::{find_adb_path, find_scrcpy_path, hidden_command, resolve_dex_path};
use serde::Deserialize;
use std::path::Path;
use std::process::Child;
use std::time::Instant;

#[derive(Debug, Clone)]
pub struct DisplayInfoItem {
    pub id: i32,
    pub name: String,
    pub width: i32,
    pub height: i32,
    pub is_virtual: bool,
}

impl DisplayInfoItem {
    pub fn label(&self) -> String {
        let kind = if self.id == 0 {
            "主屏"
        } else if self.is_virtual {
            "虚拟屏"
        } else {
            "副屏"
        };
        if self.width > 0 && self.height > 0 {
            format!(
                "{} · {} [{}] ({}×{})",
                self.id, self.name, kind, self.width, self.height
            )
        } else {
            format!("{} · {} [{}]", self.id, self.name, kind)
        }
    }
}

#[derive(Debug, Clone)]
pub struct DeviceInfo {
    pub serial: String,
    pub state: String,
    pub model: String,
    pub abi: String,
    pub sdk_int: i32,
    pub width: i32,
    pub height: i32,
    pub battery: i32,
}

#[derive(Debug, Clone)]
pub struct ScreenFrame {
    pub rgba: Vec<u8>,
    pub width: usize,
    pub height: usize,
    pub elapsed_ms: u64,
}

impl ScreenFrame {
    pub fn pixel_rgb(&self, x: i32, y: i32) -> Option<[u8; 3]> {
        if x < 0 || y < 0 || (x as usize) >= self.width || (y as usize) >= self.height {
            return None;
        }
        let idx = ((y as usize) * self.width + (x as usize)) * 4;
        if idx + 2 < self.rgba.len() {
            Some([self.rgba[idx], self.rgba[idx + 1], self.rgba[idx + 2]])
        } else {
            None
        }
    }

    pub fn pixel_hex(&self, x: i32, y: i32) -> Option<String> {
        let [r, g, b] = self.pixel_rgb(x, y)?;
        Some(format!("{:02X}{:02X}{:02X}", r, g, b))
    }

    pub fn crop_to_png(&self, x1: i32, y1: i32, x2: i32, y2: i32, out_path: &Path) -> Result<(u32, u32), String> {
        let l = x1.min(x2).clamp(0, self.width.saturating_sub(1) as i32) as usize;
        let t = y1.min(y2).clamp(0, self.height.saturating_sub(1) as i32) as usize;
        let r = x1.max(x2).clamp(1, self.width as i32) as usize;
        let b = y1.max(y2).clamp(1, self.height as i32) as usize;
        if r <= l || b <= t {
            return Err("框选区域尺寸无效".to_string());
        }
        let w = r - l;
        let h = b - t;
        let mut buf = vec![0u8; w * h * 4];
        for row in 0..h {
            let src_off = ((t + row) * self.width + l) * 4;
            let dst_off = row * w * 4;
            buf[dst_off..dst_off + w * 4].copy_from_slice(&self.rgba[src_off..src_off + w * 4]);
        }
        let img = image::RgbaImage::from_raw(w as u32, h as u32, buf)
            .ok_or_else(|| "构造裁剪图像失败".to_string())?;
        if let Some(parent) = out_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        img.save_with_format(out_path, image::ImageFormat::Png)
            .map_err(|e| format!("保存裁剪图片失败: {}", e))?;
        Ok((w as u32, h as u32))
    }

    pub fn save_full_png(&self, out_path: &Path) -> Result<(), String> {
        self.crop_to_png(0, 0, self.width as i32, self.height as i32, out_path)
            .map(|_| ())
    }

    pub fn crop_to_png_bytes(&self, x1: i32, y1: i32, x2: i32, y2: i32) -> Result<(Vec<u8>, u32, u32), String> {
        let cropped = self.crop_frame(x1, y1, x2, y2)?;
        let img = image::RgbaImage::from_raw(cropped.width as u32, cropped.height as u32, cropped.rgba)
            .ok_or_else(|| "构造裁剪图像失败".to_string())?;
        let mut cursor = std::io::Cursor::new(Vec::new());
        img.write_to(&mut cursor, image::ImageFormat::Png)
            .map_err(|e| format!("编码 PNG 失败: {}", e))?;
        Ok((cursor.into_inner(), cropped.width as u32, cropped.height as u32))
    }

    pub fn load_from_bytes(bytes: &[u8]) -> Result<Self, String> {
        let t0 = Instant::now();
        let img = image::load_from_memory(bytes)
            .map_err(|e| format!("解析内存图片失败: {}", e))?
            .to_rgba8();
        let (w, h) = img.dimensions();
        Ok(Self {
            rgba: img.into_raw(),
            width: w as usize,
            height: h as usize,
            elapsed_ms: t0.elapsed().as_millis() as u64,
        })
    }

    pub fn load_from_path(path: &Path) -> Result<Self, String> {
        let t0 = Instant::now();
        let img = image::open(path)
            .map_err(|e| format!("载入图片失败 {}: {}", path.display(), e))?
            .to_rgba8();
        let (w, h) = img.dimensions();
        Ok(Self {
            rgba: img.into_raw(),
            width: w as usize,
            height: h as usize,
            elapsed_ms: t0.elapsed().as_millis() as u64,
        })
    }

    pub fn rotate_90_cw(&self) -> Self {
        let new_w = self.height;
        let new_h = self.width;
        let mut out = vec![0u8; new_w * new_h * 4];
        for y in 0..self.height {
            for x in 0..self.width {
                let nx = self.height - 1 - y;
                let ny = x;
                let src = (y * self.width + x) * 4;
                let dst = (ny * new_w + nx) * 4;
                out[dst..dst + 4].copy_from_slice(&self.rgba[src..src + 4]);
            }
        }
        Self {
            rgba: out,
            width: new_w,
            height: new_h,
            elapsed_ms: 0,
        }
    }

    pub fn crop_frame(&self, x1: i32, y1: i32, x2: i32, y2: i32) -> Result<Self, String> {
        let l = x1.min(x2).clamp(0, self.width.saturating_sub(1) as i32) as usize;
        let t = y1.min(y2).clamp(0, self.height.saturating_sub(1) as i32) as usize;
        let r = x1.max(x2).clamp(1, self.width as i32) as usize;
        let b = y1.max(y2).clamp(1, self.height as i32) as usize;
        if r <= l || b <= t {
            return Err("选区无效".to_string());
        }
        let w = r - l;
        let h = b - t;
        let mut buf = vec![0u8; w * h * 4];
        for row in 0..h {
            let src_off = ((t + row) * self.width + l) * 4;
            let dst_off = row * w * 4;
            buf[dst_off..dst_off + w * 4].copy_from_slice(&self.rgba[src_off..src_off + w * 4]);
        }
        Ok(Self {
            rgba: buf,
            width: w,
            height: h,
            elapsed_ms: 0,
        })
    }
}

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct UiNode {
    pub id: usize,
    pub depth: usize,
    pub index: i32,
    pub drawing_order: i32,
    pub text: String,
    pub resource_id: String,
    pub class_name: String,
    pub package_name: String,
    pub content_desc: String,
    pub clickable: bool,
    pub long_clickable: bool,
    pub checkable: bool,
    pub checked: bool,
    pub enabled: bool,
    pub focusable: bool,
    pub scrollable: bool,
    pub selected: bool,
    pub editable: bool,
    pub bounds: [i32; 4],
    pub center_x: i32,
    pub center_y: i32,
}

#[derive(Debug, Clone)]
pub struct ScrcpyConfig {
    pub display_id: i32,
    pub max_size: i32,
    pub bit_rate_mbps: i32,
    pub stay_awake: bool,
    pub always_on_top: bool,
    pub turn_screen_off: bool,
}

impl Default for ScrcpyConfig {
    fn default() -> Self {
        Self {
            display_id: 0,
            max_size: 1080,
            bit_rate_mbps: 8,
            stay_awake: true,
            always_on_top: false,
            turn_screen_off: false,
        }
    }
}

pub struct ScrcpyController {
    child: Option<Child>,
    pub active_serial: String,
    pub active_display_id: i32,
}

impl Default for ScrcpyController {
    fn default() -> Self {
        Self {
            child: None,
            active_serial: String::new(),
            active_display_id: 0,
        }
    }
}

impl ScrcpyController {
    pub fn is_running(&mut self) -> bool {
        if let Some(ch) = self.child.as_mut() {
            match ch.try_wait() {
                Ok(None) => true,
                _ => {
                    self.child = None;
                    self.active_serial.clear();
                    false
                }
            }
        } else {
            false
        }
    }

    pub fn start(&mut self, serial: &str, model: &str, cfg: &ScrcpyConfig) -> Result<String, String> {
        self.stop();
        let scrcpy_exe = find_scrcpy_path()?;
        let scrcpy_dir = scrcpy_exe
            .parent()
            .ok_or_else(|| "无法确定 scrcpy 目录".to_string())?;

        let mut cmd = hidden_command(&scrcpy_exe);
        cmd.current_dir(scrcpy_dir);
        cmd.args(["-s", serial]);
        if cfg.display_id > 0 {
            cmd.arg(format!("--display-id={}", cfg.display_id));
        }
        if cfg.max_size > 0 {
            cmd.arg(format!("--max-size={}", cfg.max_size));
        }
        cmd.arg(format!("--video-bit-rate={}M", cfg.bit_rate_mbps.max(2)));
        cmd.arg(format!(
            "--window-title=AutoPlay Scrcpy · {} (Display {})",
            if model.is_empty() { serial } else { model },
            cfg.display_id
        ));
        if cfg.stay_awake {
            cmd.arg("--stay-awake");
        }
        if cfg.always_on_top {
            cmd.arg("--always-on-top");
        }
        if cfg.turn_screen_off {
            cmd.arg("--turn-screen-off");
        }

        let child = cmd
            .spawn()
            .map_err(|e| format!("启动内置 scrcpy 失败: {}", e))?;
        self.child = Some(child);
        self.active_serial = serial.to_string();
        self.active_display_id = cfg.display_id;
        Ok(format!(
            "已启动内置 scrcpy ({} · Display {})",
            if model.is_empty() { serial } else { model },
            cfg.display_id
        ))
    }

    pub fn stop(&mut self) {
        if let Some(mut ch) = self.child.take() {
            let _ = ch.kill();
            let _ = ch.wait();
        }
        self.active_serial.clear();
    }
}

impl Drop for ScrcpyController {
    fn drop(&mut self) {
        self.stop();
    }
}

// 本地快速图色测试工具（与 libautoplay_images.so 偏色算法完全一致）
pub fn parse_hex_rgb(hex: &str) -> Option<[i32; 3]> {
    let s = hex.trim().trim_start_matches('#').trim_start_matches("0x").trim_start_matches("0X");
    if s.len() != 6 {
        return None;
    }
    let r = i32::from_str_radix(&s[0..2], 16).ok()?;
    let g = i32::from_str_radix(&s[2..4], 16).ok()?;
    let b = i32::from_str_radix(&s[4..6], 16).ok()?;
    Some([r, g, b])
}

fn color_match(rgb: [u8; 3], target: [i32; 3], tol: [i32; 3], sim: f32) -> bool {
    let sim_bonus = ((1.0 - sim.clamp(0.1, 1.0)) * 255.0).round() as i32;
    (rgb[0] as i32 - target[0]).abs() <= tol[0] + sim_bonus
        && (rgb[1] as i32 - target[1]).abs() <= tol[1] + sim_bonus
        && (rgb[2] as i32 - target[2]).abs() <= tol[2] + sim_bonus
}

/// 在当前帧中执行本地多点找色测试（返回最多 20 个命中点）
pub fn test_find_multi_colors(
    frame: &ScreenFrame,
    roi: [i32; 4],
    anchor_hex: &str,
    anchor_tol: &str,
    offsets: &[(i32, i32, String, String)],
    sim: f32,
) -> Vec<[i32; 2]> {
    let Some(t0) = parse_hex_rgb(anchor_hex) else {
        return Vec::new();
    };
    let tol0 = parse_hex_rgb(anchor_tol).unwrap_or([0x10, 0x10, 0x10]);
    let parsed_offs: Vec<(i32, i32, [i32; 3], [i32; 3])> = offsets
        .iter()
        .filter_map(|(dx, dy, c, t)| {
            let tc = parse_hex_rgb(c)?;
            let tt = parse_hex_rgb(t).unwrap_or(tol0);
            Some((*dx, *dy, tc, tt))
        })
        .collect();

    let x1 = roi[0].max(0) as usize;
    let y1 = roi[1].max(0) as usize;
    let x2 = if roi[2] <= 0 { frame.width } else { (roi[2] as usize).min(frame.width) };
    let y2 = if roi[3] <= 0 { frame.height } else { (roi[3] as usize).min(frame.height) };

    let mut hits = Vec::new();
    for y in y1..y2 {
        for x in x1..x2 {
            let idx = (y * frame.width + x) * 4;
            let rgb = [frame.rgba[idx], frame.rgba[idx + 1], frame.rgba[idx + 2]];
            if !color_match(rgb, t0, tol0, sim) {
                continue;
            }
            let mut all_ok = true;
            for &(dx, dy, tc, tt) in &parsed_offs {
                let nx = x as i32 + dx;
                let ny = y as i32 + dy;
                match frame.pixel_rgb(nx, ny) {
                    Some(prgb) if color_match(prgb, tc, tt, sim) => {}
                    _ => {
                        all_ok = false;
                        break;
                    }
                }
            }
            if all_ok {
                hits.push([x as i32, y as i32]);
                if hits.len() >= 20 {
                    return hits;
                }
            }
        }
    }
    hits
}

/// 在当前帧中执行本地多点比色测试（固定坐标全部匹配返回 true）
pub fn test_detect_multi_colors(
    frame: &ScreenFrame,
    points: &[(i32, i32, String, String)],
    sim: f32,
) -> (bool, usize) {
    let mut matched = 0usize;
    for (x, y, hex, tol) in points {
        let Some(tc) = parse_hex_rgb(hex) else { continue };
        let tt = parse_hex_rgb(tol).unwrap_or([0x10, 0x10, 0x10]);
        if let Some(rgb) = frame.pixel_rgb(*x, *y) {
            if color_match(rgb, tc, tt, sim) {
                matched += 1;
            }
        }
    }
    (!points.is_empty() && matched == points.len(), matched)
}

/// 在当前帧中执行本地快速模板匹配测试（用于「图色助手 -> 本地测试 -> 模板找图」）
pub fn test_find_template(
    frame: &ScreenFrame,
    tpl: &ScreenFrame,
    roi: [i32; 4],
    sim: f32,
) -> Option<([i32; 4], f32)> {
    if tpl.width == 0 || tpl.height == 0 || tpl.width > frame.width || tpl.height > frame.height {
        return None;
    }
    let x1 = roi[0].max(0) as usize;
    let y1 = roi[1].max(0) as usize;
    let x2 = if roi[2] <= 0 { frame.width } else { (roi[2] as usize).min(frame.width) };
    let y2 = if roi[3] <= 0 { frame.height } else { (roi[3] as usize).min(frame.height) };
    if x2 < x1 + tpl.width || y2 < y1 + tpl.height {
        return None;
    }
    let max_x = x2 - tpl.width;
    let max_y = y2 - tpl.height;

    // 采样最多 64 个均匀网格点做高速粗筛 + 全像素精算
    let step_x = (tpl.width / 8).max(1);
    let step_y = (tpl.height / 8).max(1);
    let mut samples: Vec<(usize, usize, i32, i32, i32)> = Vec::new();
    let mut ty = 0;
    while ty < tpl.height {
        let mut tx = 0;
        while tx < tpl.width {
            let idx = (ty * tpl.width + tx) * 4;
            samples.push((
                tx,
                ty,
                tpl.rgba[idx] as i32,
                tpl.rgba[idx + 1] as i32,
                tpl.rgba[idx + 2] as i32,
            ));
            tx += step_x;
        }
        ty += step_y;
    }
    if samples.is_empty() {
        return None;
    }
    let max_diff_sum = ((1.0 - sim.clamp(0.1, 1.0)) * 255.0 * 3.0 * samples.len() as f32) as i64;

    let mut best_score = 0.0_f32;
    let mut best_pos: Option<(usize, usize)> = None;
    for y in (y1..=max_y).step_by(2) {
        for x in (x1..=max_x).step_by(2) {
            let mut diff: i64 = 0;
            let mut ok = true;
            for &(tx, ty, r, g, b) in &samples {
                let idx = ((y + ty) * frame.width + (x + tx)) * 4;
                diff += (frame.rgba[idx] as i32 - r).abs() as i64
                    + (frame.rgba[idx + 1] as i32 - g).abs() as i64
                    + (frame.rgba[idx + 2] as i32 - b).abs() as i64;
                if diff > max_diff_sum {
                    ok = false;
                    break;
                }
            }
            if ok {
                let score = 1.0 - (diff as f32) / (255.0 * 3.0 * samples.len() as f32);
                if score > best_score {
                    best_score = score;
                    best_pos = Some((x, y));
                }
            }
        }
    }
    // 局部 1px 精修
    let (bx, by) = best_pos?;
    let mut refined_score = best_score;
    let mut refined_pos = (bx, by);
    let rx0 = bx.saturating_sub(2).max(x1);
    let ry0 = by.saturating_sub(2).max(y1);
    let rx1 = (bx + 2).min(max_x);
    let ry1 = (by + 2).min(max_y);
    for y in ry0..=ry1 {
        for x in rx0..=rx1 {
            let mut diff: i64 = 0;
            for &(tx, ty, r, g, b) in &samples {
                let idx = ((y + ty) * frame.width + (x + tx)) * 4;
                diff += (frame.rgba[idx] as i32 - r).abs() as i64
                    + (frame.rgba[idx + 1] as i32 - g).abs() as i64
                    + (frame.rgba[idx + 2] as i32 - b).abs() as i64;
            }
            let score = 1.0 - (diff as f32) / (255.0 * 3.0 * samples.len() as f32);
            if score > refined_score {
                refined_score = score;
                refined_pos = (x, y);
            }
        }
    }
    if refined_score >= sim {
        Some((
            [
                refined_pos.0 as i32,
                refined_pos.1 as i32,
                (refined_pos.0 + tpl.width) as i32,
                (refined_pos.1 + tpl.height) as i32,
            ],
            refined_score,
        ))
    } else {
        None
    }
}

pub fn adb_connect(addr: &str) -> Result<String, String> {
    let adb = find_adb_path()?;
    let out = hidden_command(&adb)
        .args(["connect", addr.trim()])
        .output()
        .map_err(|e| format!("adb connect 执行失败: {}", e))?;
    let txt = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(txt.trim().to_string())
}

#[allow(dead_code)]
pub fn adb_disconnect(addr: &str) -> Result<String, String> {
    let adb = find_adb_path()?;
    let out = hidden_command(&adb)
        .args(["disconnect", addr.trim()])
        .output()
        .map_err(|e| format!("adb disconnect 执行失败: {}", e))?;
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

pub fn adb_restart_server() -> Result<String, String> {
    let adb = find_adb_path()?;
    let _ = hidden_command(&adb).args(["kill-server"]).output();
    let out = hidden_command(&adb)
        .args(["start-server"])
        .output()
        .map_err(|e| format!("重启 ADB 失败: {}", e))?;
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn adb_shell_text(adb: &Path, serial: &str, shell_cmd: &str) -> Result<String, String> {
    let out = hidden_command(adb)
        .args(["-s", serial, "shell", shell_cmd])
        .output()
        .map_err(|e| format!("执行 adb shell 失败: {}", e))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(format!("adb shell 错误: {}", stderr.trim()));
    }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}

pub fn list_devices() -> Result<Vec<DeviceInfo>, String> {
    let adb = find_adb_path()?;
    let out = hidden_command(&adb)
        .args(["devices"])
        .output()
        .map_err(|e| format!("执行 adb devices 失败: {}", e))?;

    let stdout = String::from_utf8_lossy(&out.stdout);
    let mut devices = Vec::new();

    for line in stdout.lines().skip(1) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let serial = match parts.next() {
            Some(s) => s.to_string(),
            None => continue,
        };
        let state = parts.next().unwrap_or("unknown").to_string();

        if state != "device" {
            devices.push(DeviceInfo {
                serial,
                state,
                model: String::new(),
                abi: String::new(),
                sdk_int: 0,
                width: 0,
                height: 0,
                battery: -1,
            });
            continue;
        }

        let probe = adb_shell_text(
            &adb,
            &serial,
            "echo MODEL=$(getprop ro.product.model); echo ABI=$(getprop ro.product.cpu.abi); echo SDK=$(getprop ro.build.version.sdk); echo SIZE=$(wm size | tail -n 1); echo BAT=$(dumpsys battery | grep 'level:' | head -n 1)",
        )
        .unwrap_or_default();

        let mut model = String::new();
        let mut abi = String::new();
        let mut sdk_int = 0;
        let mut width = 0;
        let mut height = 0;
        let mut battery = -1;

        for l in probe.lines() {
            let l = l.trim();
            if let Some(v) = l.strip_prefix("MODEL=") {
                model = v.trim().to_string();
            } else if let Some(v) = l.strip_prefix("ABI=") {
                abi = v.trim().to_string();
            } else if let Some(v) = l.strip_prefix("SDK=") {
                sdk_int = v.trim().parse().unwrap_or(0);
            } else if let Some(v) = l.strip_prefix("SIZE=") {
                if let Some(dims) = v.split(':').nth(1) {
                    let mut xy = dims.trim().split('x');
                    width = xy.next().and_then(|s| s.trim().parse().ok()).unwrap_or(0);
                    height = xy.next().and_then(|s| s.trim().parse().ok()).unwrap_or(0);
                }
            } else if let Some(v) = l.strip_prefix("BAT=") {
                if let Some(lvl) = v.split(':').nth(1) {
                    battery = lvl.trim().parse().unwrap_or(-1);
                }
            }
        }

        devices.push(DeviceInfo {
            serial,
            state,
            model,
            abi,
            sdk_int,
            width,
            height,
            battery,
        });
    }

    Ok(devices)
}

pub fn list_displays(serial: &str) -> Result<Vec<DisplayInfoItem>, String> {
    let adb = find_adb_path()?;
    // Android 12+ 优先 cmd display get-displays，旧版本回退 dumpsys display
    let out = adb_shell_text(
        &adb,
        serial,
        "cmd display get-displays 2>/dev/null || dumpsys display 2>/dev/null",
    )?;
    let mut map: std::collections::BTreeMap<i32, DisplayInfoItem> =
        std::collections::BTreeMap::new();

    for line in out.lines() {
        let trimmed = line.trim();
        if !trimmed.contains("DisplayInfo{") {
            continue;
        }
        // 解析 displayId N
        let id = if let Some(pos) = trimmed.find("displayId ") {
            trimmed[pos + 10..]
                .split(|c: char| !c.is_ascii_digit())
                .next()
                .and_then(|s| s.parse::<i32>().ok())
        } else {
            None
        };
        let Some(did) = id else { continue };

        // 解析名称 DisplayInfo{"xxx", ...
        let name = if let Some(p) = trimmed.find("DisplayInfo{\"") {
            let rest = &trimmed[p + 13..];
            rest.split('"').next().unwrap_or("Display").to_string()
        } else if did == 0 {
            "主屏".to_string()
        } else {
            format!("Display {}", did)
        };

        // 解析分辨率 real W x H 或 app W x H
        let parse_wh = |tag: &str| -> Option<(i32, i32)> {
            let p = trimmed.find(tag)?;
            let rest = &trimmed[p + tag.len()..];
            let seg = rest.split(',').next()?.trim();
            let mut xy = seg.split('x');
            let w = xy.next()?.trim().parse::<i32>().ok()?;
            let h = xy.next()?.trim().parse::<i32>().ok()?;
            Some((w, h))
        };
        let (width, height) = parse_wh("real ")
            .or_else(|| parse_wh("app "))
            .unwrap_or((0, 0));

        let is_virtual = trimmed.contains("type VIRTUAL") || did > 0 && !trimmed.contains("type INTERNAL");
        map.entry(did).or_insert(DisplayInfoItem {
            id: did,
            name,
            width,
            height,
            is_virtual,
        });
    }

    if !map.contains_key(&0) {
        map.insert(
            0,
            DisplayInfoItem {
                id: 0,
                name: "内置屏幕".to_string(),
                width: 0,
                height: 0,
                is_virtual: false,
            },
        );
    }

    Ok(map.into_values().collect())
}

pub fn capture_screen(serial: &str) -> Result<ScreenFrame, String> {
    let start = Instant::now();
    let adb = find_adb_path()?;
    let out = hidden_command(&adb)
        .args(["-s", serial, "exec-out", "screencap", "-p"])
        .output()
        .map_err(|e| format!("截屏命令执行失败: {}", e))?;

    if !out.status.success() {
        return Err(format!(
            "screencap 失败: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }

    let img = image::load_from_memory_with_format(&out.stdout, image::ImageFormat::Png)
        .map_err(|e| format!("PNG 解码失败: {}", e))?
        .to_rgba8();

    let (w, h) = img.dimensions();
    Ok(ScreenFrame {
        rgba: img.into_raw(),
        width: w as usize,
        height: h as usize,
        elapsed_ms: start.elapsed().as_millis() as u64,
    })
}

#[derive(Debug, Deserialize)]
struct DexBounds {
    #[serde(rename = "Left", default)]
    left: i32,
    #[serde(rename = "Top", default)]
    top: i32,
    #[serde(rename = "Right", default)]
    right: i32,
    #[serde(rename = "Bottom", default)]
    bottom: i32,
    #[serde(rename = "CenterX", default)]
    center_x: i32,
    #[serde(rename = "CenterY", default)]
    center_y: i32,
    #[serde(rename = "Width", default)]
    width: i32,
    #[serde(rename = "Height", default)]
    height: i32,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DexUiNode {
    #[serde(default)]
    node_id: usize,
    #[serde(default)]
    id: String,
    #[serde(default)]
    text: String,
    #[serde(default)]
    desc: String,
    #[serde(default)]
    class_name: String,
    #[serde(default)]
    package_name: String,
    #[serde(default)]
    visible: bool,
    #[serde(default)]
    clickable: bool,
    #[serde(default)]
    long_clickable: bool,
    #[serde(default)]
    checkable: bool,
    #[serde(default)]
    checked: bool,
    #[serde(default)]
    enabled: bool,
    #[serde(default)]
    focusable: bool,
    #[serde(default)]
    scrollable: bool,
    #[serde(default)]
    selected: bool,
    #[serde(default)]
    editable: bool,
    #[serde(default)]
    index: i32,
    #[serde(default)]
    drawing_order: i32,
    bounds: Option<DexBounds>,
}

fn ensure_inspect_dex_pushed(adb: &Path, repo_root: &Path, serial: &str) -> Result<(), String> {
    let dex_path = resolve_dex_path(repo_root);
    if !dex_path.exists() {
        return Err(format!(
            "未找到 autoplay.dex ({})，请确保 runtime/dex/autoplay.dex 存在",
            dex_path.display()
        ));
    }
    let local_len = std::fs::metadata(&dex_path)
        .map(|m| m.len().to_string())
        .unwrap_or_default();
    let remote_len = adb_shell_text(
        adb,
        serial,
        "stat -c %s /data/local/tmp/autoplay_inspect.dex 2>/dev/null || echo 0",
    )
    .unwrap_or_default();
    if remote_len.trim() != local_len {
        let _ = adb_shell_text(adb, serial, "rm -f /data/local/tmp/autoplay_inspect.dex");
        let push = hidden_command(adb)
            .args(["-s", serial, "push"])
            .arg(&dex_path)
            .arg("/data/local/tmp/autoplay_inspect.dex")
            .output()
            .map_err(|e| format!("推送 inspect dex 失败: {}", e))?;
        if !push.status.success() {
            return Err(format!(
                "推送 inspect dex 失败: {}",
                String::from_utf8_lossy(&push.stderr).trim()
            ));
        }
        let _ = adb_shell_text(adb, serial, "chmod 444 /data/local/tmp/autoplay_inspect.dex");
    }
    Ok(())
}

fn parse_dex_nodes_json(ok_line: &str) -> Result<Vec<UiNode>, String> {
    let raw_nodes: Vec<DexUiNode> =
        serde_json::from_str(ok_line).map_err(|e| format!("解析节点 JSON 失败: {}", e))?;

    let mut nodes = Vec::with_capacity(raw_nodes.len());
    for (idx, n) in raw_nodes.into_iter().enumerate() {
        if !n.visible {
            continue;
        }
        let Some(b) = n.bounds else { continue };
        if b.width <= 0 || b.height <= 0 {
            continue;
        }
        nodes.push(UiNode {
            id: if n.node_id > 0 { n.node_id } else { idx + 1 },
            depth: 0,
            index: n.index,
            drawing_order: n.drawing_order,
            text: n.text,
            resource_id: n.id,
            class_name: n.class_name,
            package_name: n.package_name,
            content_desc: n.desc,
            clickable: n.clickable,
            long_clickable: n.long_clickable,
            checkable: n.checkable,
            checked: n.checked,
            enabled: n.enabled,
            focusable: n.focusable,
            scrollable: n.scrollable,
            selected: n.selected,
            editable: n.editable,
            bounds: [b.left, b.top, b.right, b.bottom],
            center_x: b.center_x,
            center_y: b.center_y,
        });
    }

    // 基于 DFS 先序 + 矩形包含关系还原真实的控件树缩进层级 (depth)
    let mut stack: Vec<(usize, [i32; 4])> = Vec::new();
    for node in &mut nodes {
        let nb = node.bounds;
        while let Some(&(_, pb)) = stack.last() {
            let contained = nb[0] >= pb[0] - 2
                && nb[1] >= pb[1] - 2
                && nb[2] <= pb[2] + 2
                && nb[3] <= pb[3] + 2;
            if contained {
                break;
            }
            stack.pop();
        }
        node.depth = stack.len().min(16);
        stack.push((node.id, nb));
    }

    Ok(nodes)
}

/// 当虚拟屏开启 FLAG_SECURE 或旧系统拒绝跨进程截屏时，根据真实分辨率与节点 bounds 生成深色线框预览画布，
/// 保证节点树查看、点击定位与找节点测试依然 100% 可用。
fn synthesize_wireframe_frame(
    width: usize,
    height: usize,
    nodes: &[UiNode],
    elapsed_ms: u64,
) -> ScreenFrame {
    let w = width.clamp(240, 2560);
    let h = height.clamp(240, 2560);
    let mut rgba = vec![0u8; w * h * 4];
    // 深石墨底色
    for px in rgba.chunks_exact_mut(4) {
        px[0] = 18;
        px[1] = 20;
        px[2] = 26;
        px[3] = 255;
    }
    let mut draw_rect = |l: i32, t: i32, r: i32, b: i32, col: [u8; 3], fill_alpha: u8| {
        let x0 = l.clamp(0, w as i32 - 1) as usize;
        let y0 = t.clamp(0, h as i32 - 1) as usize;
        let x1 = r.clamp(0, w as i32 - 1) as usize;
        let y1 = b.clamp(0, h as i32 - 1) as usize;
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        if fill_alpha > 0 {
            let a = fill_alpha as u16;
            let inv = 255 - a;
            for y in y0..=y1 {
                for x in x0..=x1 {
                    let i = (y * w + x) * 4;
                    rgba[i] = ((rgba[i] as u16 * inv + col[0] as u16 * a) / 255) as u8;
                    rgba[i + 1] = ((rgba[i + 1] as u16 * inv + col[1] as u16 * a) / 255) as u8;
                    rgba[i + 2] = ((rgba[i + 2] as u16 * inv + col[2] as u16 * a) / 255) as u8;
                }
            }
        }
        for x in x0..=x1 {
            for &y in &[y0, y1] {
                let i = (y * w + x) * 4;
                rgba[i] = col[0];
                rgba[i + 1] = col[1];
                rgba[i + 2] = col[2];
            }
        }
        for y in y0..=y1 {
            for &x in &[x0, x1] {
                let i = (y * w + x) * 4;
                rgba[i] = col[0];
                rgba[i + 1] = col[1];
                rgba[i + 2] = col[2];
            }
        }
    };
    for n in nodes {
        let [l, t, r, b] = n.bounds;
        if n.clickable {
            draw_rect(l, t, r, b, [62, 185, 130], 26);
        } else if !n.text.is_empty() || !n.content_desc.is_empty() {
            draw_rect(l, t, r, b, [120, 165, 225], 16);
        } else {
            draw_rect(l, t, r, b, [60, 68, 82], 0);
        }
    }
    ScreenFrame {
        rgba,
        width: w,
        height: h,
        elapsed_ms,
    }
}

pub fn capture_screen_for_display(
    _repo_root: &Path,
    serial: &str,
    display_id: i32,
) -> Result<ScreenFrame, String> {
    if display_id <= 0 {
        return capture_screen(serial);
    }
    let start = Instant::now();
    let adb = find_adb_path()?;

    // 1. 优先读取虚拟屏实时帧快照（AutoPlay vdisplay 在 Android 10~16 上跨进程通用、像素级真实画面）
    let live_png = format!("/data/local/tmp/autoplay_vd_live_{}.png", display_id);
    if let Ok(cat) = hidden_command(&adb)
        .args(["-s", serial, "exec-out", "cat", &live_png])
        .output()
    {
        if cat.status.success() && cat.stdout.len() > 64 {
            if let Ok(mut frame) = ScreenFrame::load_from_bytes(&cat.stdout) {
                frame.elapsed_ms = start.elapsed().as_millis() as u64;
                return Ok(frame);
            }
        }
    }

    // 2. 回退 screencap -d <displayId> -p（适用于副屏或支持物理/公开句柄的虚拟屏）
    if let Ok(out) = hidden_command(&adb)
        .args([
            "-s",
            serial,
            "exec-out",
            "screencap",
            "-d",
            &display_id.to_string(),
            "-p",
        ])
        .output()
    {
        if out.status.success() && out.stdout.len() > 64 {
            if let Ok(mut frame) = ScreenFrame::load_from_bytes(&out.stdout) {
                frame.elapsed_ms = start.elapsed().as_millis() as u64;
                return Ok(frame);
            }
        }
    }

    Err(format!(
        "无法直接截取虚拟屏 #{} 画面（可能未运行、已销毁或系统限制跨进程抓屏）",
        display_id
    ))
}

/// 一次性抓取指定屏幕（主屏或虚拟屏 displayId > 0）的画面与完整 UI 节点树
pub fn dump_ui_nodes_and_screen(
    repo_root: &Path,
    serial: &str,
    display_id: i32,
) -> Result<(ScreenFrame, Vec<UiNode>), String> {
    if display_id <= 0 {
        let frame = capture_screen(serial)?;
        let nodes = dump_ui_nodes(repo_root, serial, 0)?;
        return Ok((frame, nodes));
    }

    let start = Instant::now();
    let adb = find_adb_path()?;
    ensure_inspect_dex_pushed(&adb, repo_root, serial)?;

    // 在单次 app_process 会话里抓取虚拟屏完整 UI 节点树
    let cmd = format!(
        r#"printf 'UI_FIND {{"displayId":{d},"snapshot":true}}\nQUIT\n' | CLASSPATH=/data/local/tmp/autoplay_inspect.dex app_process / com.autoplay.engine.Main --stdio"#,
        d = display_id
    );
    let stdout = adb_shell_text(&adb, serial, &cmd)?;

    let ok_line = stdout
        .lines()
        .find_map(|l| {
            let rest = l.trim().strip_prefix("OK ")?;
            if rest.starts_with('[') { Some(rest) } else { None }
        })
        .ok_or_else(|| format!("虚拟屏 #{} DEX 节点抓取失败: {}", display_id, stdout.trim()))?;
    let nodes = parse_dex_nodes_json(ok_line)?;

    // 尝试获取真实虚拟屏截图（优先 vdisplay 实时帧快照 -> 回退 screencap -d -> 兜底线框预览画布）
    let mut frame_opt: Option<ScreenFrame> = None;
    let live_png = format!("/data/local/tmp/autoplay_vd_live_{}.png", display_id);
    if let Ok(cat) = hidden_command(&adb)
        .args(["-s", serial, "exec-out", "cat", &live_png])
        .output()
    {
        if cat.status.success() && cat.stdout.len() > 64 {
            if let Ok(f) = ScreenFrame::load_from_bytes(&cat.stdout) {
                frame_opt = Some(f);
            }
        }
    }
    if frame_opt.is_none() {
        if let Ok(out) = hidden_command(&adb)
            .args([
                "-s",
                serial,
                "exec-out",
                "screencap",
                "-d",
                &display_id.to_string(),
                "-p",
            ])
            .output()
        {
            if out.status.success() && out.stdout.len() > 64 {
                if let Ok(f) = ScreenFrame::load_from_bytes(&out.stdout) {
                    frame_opt = Some(f);
                }
            }
        }
    }

    let elapsed = start.elapsed().as_millis() as u64;
    let frame = if let Some(mut f) = frame_opt {
        f.elapsed_ms = elapsed;
        f
    } else {
        // 查询虚拟屏真实宽高（若查不到则由节点边界推导），生成高清暗色线框画布确保节点调试永不失败
        let (mut w, mut h) = list_displays(serial)
            .ok()
            .and_then(|ds| ds.into_iter().find(|d| d.id == display_id))
            .map(|d| (d.width as usize, d.height as usize))
            .unwrap_or((0, 0));
        if w == 0 || h == 0 {
            let mut max_r = 720usize;
            let mut max_b = 1280usize;
            for n in &nodes {
                max_r = max_r.max(n.bounds[2].max(0) as usize);
                max_b = max_b.max(n.bounds[3].max(0) as usize);
            }
            w = max_r;
            h = max_b;
        }
        synthesize_wireframe_frame(w, h, &nodes, elapsed)
    };

    Ok((frame, nodes))
}

pub fn dump_ui_nodes(repo_root: &Path, serial: &str, display_id: i32) -> Result<Vec<UiNode>, String> {
    let adb = find_adb_path()?;
    ensure_inspect_dex_pushed(&adb, repo_root, serial)?;

    let cmd = format!(
        r#"printf 'UI_FIND {{"displayId":{},"snapshot":true}}\nQUIT\n' | CLASSPATH=/data/local/tmp/autoplay_inspect.dex app_process / com.autoplay.engine.Main --stdio"#,
        display_id
    );
    let stdout = adb_shell_text(&adb, serial, &cmd)?;

    let ok_line = stdout
        .lines()
        .find_map(|l| l.trim().strip_prefix("OK "))
        .ok_or_else(|| format!("DEX 节点抓取失败: {}", stdout.trim()))?;

    parse_dex_nodes_json(ok_line)
}

#[derive(Debug, Clone)]
pub struct SelectorOptions {
    pub use_id: bool,
    pub use_text: bool,
    pub use_desc: bool,
    pub use_class: bool,
    pub use_package: bool,
    pub use_clickable: bool,
    pub use_bounds: bool,
    pub display_id: i32,
    pub action: String, // "ClickCenter" | "Click" | "WaitFor" | "FindOnce" | "SetText"
}

impl Default for SelectorOptions {
    fn default() -> Self {
        Self {
            use_id: true,
            use_text: true,
            use_desc: false,
            use_class: false,
            use_package: false,
            use_clickable: false,
            use_bounds: false,
            display_id: 0,
            action: "ClickCenter".to_string(),
        }
    }
}

pub fn build_custom_selector_snippet(node: &UiNode, opt: &SelectorOptions) -> String {
    let esc = |s: &str| {
        s.replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('\n', "\\n")
    };
    let mut parts = vec![format!("uiacc.New({})", opt.display_id)];
    if opt.use_id && !node.resource_id.is_empty() {
        parts.push(format!("Id(\"{}\")", esc(&node.resource_id)));
    }
    if opt.use_text && !node.text.is_empty() {
        parts.push(format!("Text(\"{}\")", esc(&node.text)));
    }
    if opt.use_desc && !node.content_desc.is_empty() {
        parts.push(format!("Desc(\"{}\")", esc(&node.content_desc)));
    }
    if opt.use_class && !node.class_name.is_empty() {
        parts.push(format!("ClassName(\"{}\")", esc(&node.class_name)));
    }
    if opt.use_package && !node.package_name.is_empty() {
        parts.push(format!("PackageName(\"{}\")", esc(&node.package_name)));
    }
    if opt.use_clickable {
        parts.push(format!("Clickable({})", node.clickable));
    }
    if opt.use_bounds {
        parts.push(format!(
            "Bounds({}, {}, {}, {})",
            node.bounds[0], node.bounds[1], node.bounds[2], node.bounds[3]
        ));
    }
    if parts.len() == 1 {
        if !node.resource_id.is_empty() {
            parts.push(format!("Id(\"{}\")", esc(&node.resource_id)));
        } else if !node.text.is_empty() {
            parts.push(format!("Text(\"{}\")", esc(&node.text)));
        } else if !node.content_desc.is_empty() {
            parts.push(format!("Desc(\"{}\")", esc(&node.content_desc)));
        } else if !node.class_name.is_empty() {
            parts.push(format!("ClassName(\"{}\")", esc(&node.class_name)));
        }
    }
    let chain = parts.join(":");
    match opt.action.as_str() {
        "Click" => format!("local obj = {}:WaitFor(3000)\nif obj then\n    obj:Click()\nend", chain),
        "FindOnce" => format!("local obj = {}:FindOnce()\nif obj then\n    print(obj:GetText(), obj:GetBounds().CenterX, obj:GetBounds().CenterY)\nend", chain),
        "WaitFor" => format!("local obj = {}:WaitFor(5000)\nif obj then\n    print(\"找到节点:\", obj:ToString())\nend", chain),
        "SetText" => format!("local obj = {}:WaitFor(3000)\nif obj then\n    obj:SetText(\"输入内容\")\nend", chain),
        _ => format!("local obj = {}:WaitFor(3000)\nif obj then\n    obj:ClickCenter()\nend", chain),
    }
}

#[allow(dead_code)]
pub fn build_selector_snippet(node: &UiNode) -> String {
    build_custom_selector_snippet(node, &SelectorOptions::default())
}
