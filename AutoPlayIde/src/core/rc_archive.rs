use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;
use flate2::Compression;
use std::fs;
use std::io::{Read, Write};
use std::path::Path;

/// 单个 .rc 资源包内的文件条目
#[derive(Debug, Clone)]
pub struct RcEntry {
    pub name: String,
    pub data: Vec<u8>,
}

/// 标准 ZIP 结构的 .rc 资源包容器（像文件夹一样管理图片/点阵/字库/任意资源）
#[derive(Debug, Clone, Default)]
pub struct RcArchive {
    pub entries: Vec<RcEntry>,
}

const ZIP_LOCAL_SIG: u32 = 0x0403_4b50;
const ZIP_CD_SIG: u32 = 0x0201_4b50;
const ZIP_EOCD_SIG: u32 = 0x0605_4b50;

pub const DEFAULT_RC_ENTRIES: &[&str] = &[
    "compare-colors.txt",
    "find-colors.txt",
    "fonts.txt",
];

fn read_u16_le(buf: &[u8], off: usize) -> Option<u16> {
    let b = buf.get(off..off + 2)?;
    Some(u16::from_le_bytes([b[0], b[1]]))
}

fn read_u32_le(buf: &[u8], off: usize) -> Option<u32> {
    let b = buf.get(off..off + 4)?;
    Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

pub fn is_zip_bytes(bytes: &[u8]) -> bool {
    bytes.len() >= 4
        && (bytes[0..4] == [0x50, 0x4b, 0x03, 0x04] || bytes[0..4] == [0x50, 0x4b, 0x05, 0x06])
}

pub fn sanitize_entry_name(raw: &str) -> String {
    let normalized = raw.replace('\\', "/");
    let parts: Vec<&str> = normalized
        .split('/')
        .map(|s| s.trim())
        .filter(|s| !s.is_empty() && *s != "." && *s != "..")
        .collect();
    parts.join("/")
}

pub fn is_image_name(name: &str) -> bool {
    let lower = name.to_lowercase();
    lower.ends_with(".png")
        || lower.ends_with(".jpg")
        || lower.ends_with(".jpeg")
        || lower.ends_with(".bmp")
        || lower.ends_with(".webp")
}

pub fn is_text_name(name: &str) -> bool {
    let lower = name.to_lowercase();
    lower.ends_with(".txt")
        || lower.ends_with(".json")
        || lower.ends_with(".ini")
        || lower.ends_with(".cfg")
        || lower.ends_with(".lua")
        || lower.ends_with(".xml")
        || lower.ends_with(".ui")
        || lower.ends_with(".csv")
        || lower.ends_with(".md")
        || lower.ends_with(".yaml")
        || lower.ends_with(".yml")
}

pub fn format_rc_size(bytes: usize) -> String {
    if bytes < 1024 {
        format!("{} B", bytes)
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.2} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

impl RcArchive {
    /// 创建默认资源包（内置 compare-colors.txt / find-colors.txt / fonts.txt）
    pub fn new_default() -> Self {
        let entries = DEFAULT_RC_ENTRIES
            .iter()
            .map(|&name| RcEntry {
                name: name.to_string(),
                data: Vec::new(),
            })
            .collect();
        Self { entries }
    }

    /// 从磁盘加载 .rc 资源包；兼容旧版纯文本 .rc（平滑迁移，不丢失原有内容）
    pub fn load(path: &Path) -> Result<Self, String> {
        if !path.exists() {
            return Ok(Self::new_default());
        }
        let bytes = fs::read(path).map_err(|e| format!("读取 {} 失败: {}", path.display(), e))?;
        if bytes.is_empty() {
            return Ok(Self::new_default());
        }
        if is_zip_bytes(&bytes) {
            Self::from_zip_bytes(&bytes)
        } else {
            // 兼容旧版纯文本 JSON/配置 .rc：保留默认三文件，并将旧文本保留到 legacy-config.txt
            let mut arc = Self::new_default();
            let trimmed = String::from_utf8_lossy(&bytes);
            if !trimmed.trim().is_empty() {
                arc.upsert_entry("legacy-config.txt".to_string(), bytes);
            }
            Ok(arc)
        }
    }

    /// 解析标准 ZIP 字节流（优先通过 EOCD + Central Directory 精准解析，兼容 Store 与 Deflate）
    pub fn from_zip_bytes(buf: &[u8]) -> Result<Self, String> {
        if buf.len() < 22 {
            return Err("ZIP 数据过短".to_string());
        }
        let search_start = buf.len().saturating_sub(65557);
        let mut eocd_pos = None;
        for pos in (search_start..=buf.len() - 22).rev() {
            if read_u32_le(buf, pos) == Some(ZIP_EOCD_SIG) {
                let comment_len = read_u16_le(buf, pos + 20).unwrap_or(0) as usize;
                if pos + 22 + comment_len == buf.len() {
                    eocd_pos = Some(pos);
                    break;
                }
            }
        }
        let eocd = eocd_pos.ok_or_else(|| "无效的 .rc 资源包（未找到 ZIP EOCD）".to_string())?;
        let cd_count = read_u16_le(buf, eocd + 10).unwrap_or(0) as usize;
        let cd_offset = read_u32_le(buf, eocd + 16).unwrap_or(0) as usize;

        let mut entries = Vec::with_capacity(cd_count);
        let mut cursor = cd_offset;
        for _ in 0..cd_count {
            if read_u32_le(buf, cursor) != Some(ZIP_CD_SIG) {
                break;
            }
            let method = read_u16_le(buf, cursor + 10).unwrap_or(0);
            let comp_size = read_u32_le(buf, cursor + 20).unwrap_or(0) as usize;
            let name_len = read_u16_le(buf, cursor + 28).unwrap_or(0) as usize;
            let extra_len = read_u16_le(buf, cursor + 30).unwrap_or(0) as usize;
            let comment_len = read_u16_le(buf, cursor + 32).unwrap_or(0) as usize;
            let local_off = read_u32_le(buf, cursor + 42).unwrap_or(0) as usize;

            let name_start = cursor + 46;
            let name_bytes = buf
                .get(name_start..name_start + name_len)
                .ok_or_else(|| "ZIP 目录文件名越界".to_string())?;
            let raw_name = String::from_utf8_lossy(name_bytes).to_string();
            cursor = name_start + name_len + extra_len + comment_len;

            if raw_name.ends_with('/') {
                continue;
            }
            let clean_name = sanitize_entry_name(&raw_name);
            if clean_name.is_empty() {
                continue;
            }

            if read_u32_le(buf, local_off) != Some(ZIP_LOCAL_SIG) {
                return Err(format!("ZIP 条目本地头损坏: {}", clean_name));
            }
            let l_name_len = read_u16_le(buf, local_off + 26).unwrap_or(0) as usize;
            let l_extra_len = read_u16_le(buf, local_off + 28).unwrap_or(0) as usize;
            let data_start = local_off + 30 + l_name_len + l_extra_len;
            let comp_slice = buf
                .get(data_start..data_start + comp_size)
                .ok_or_else(|| format!("ZIP 条目数据越界: {}", clean_name))?;

            let data = match method {
                0 => comp_slice.to_vec(),
                8 => {
                    let mut dec = DeflateDecoder::new(comp_slice);
                    let mut raw = Vec::new();
                    dec.read_to_end(&mut raw)
                        .map_err(|e| format!("解压 {} 失败: {}", clean_name, e))?;
                    raw
                }
                other => {
                    return Err(format!(
                        "不支持的 ZIP 压缩方式 ({}) 于 {}",
                        other, clean_name
                    ));
                }
            };
            entries.push(RcEntry {
                name: clean_name,
                data,
            });
        }

        entries.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
        Ok(Self { entries })
    }

    /// 序列化为标准 ZIP 字节流（UTF-8 标志位开启，PNG/JPG 等已压缩图片自动 Store，文本 Deflate）
    pub fn to_zip_bytes(&self) -> Result<Vec<u8>, String> {
        let mut out = Vec::new();
        let mut cd = Vec::new();

        for ent in &self.entries {
            let name = sanitize_entry_name(&ent.name);
            if name.is_empty() {
                continue;
            }
            let name_bytes = name.as_bytes();
            let crc = crc32fast::hash(&ent.data);
            let raw_len = ent.data.len() as u32;

            // 图片本身已压缩直接存 Store，其余文本/大文件用 Deflate
            let (method, payload): (u16, Vec<u8>) = if is_image_name(&name) || ent.data.len() < 64 {
                (0, ent.data.clone())
            } else {
                let mut enc = DeflateEncoder::new(Vec::new(), Compression::default());
                enc.write_all(&ent.data)
                    .map_err(|e| format!("压缩 {} 失败: {}", name, e))?;
                let comp = enc
                    .finish()
                    .map_err(|e| format!("完成压缩 {} 失败: {}", name, e))?;
                if comp.len() < ent.data.len() {
                    (8, comp)
                } else {
                    (0, ent.data.clone())
                }
            };
            let comp_len = payload.len() as u32;
            let local_offset = out.len() as u32;
            let flags: u16 = 0x0800; // UTF-8 filename flag

            // Local File Header
            out.extend_from_slice(&ZIP_LOCAL_SIG.to_le_bytes());
            out.extend_from_slice(&20u16.to_le_bytes());
            out.extend_from_slice(&flags.to_le_bytes());
            out.extend_from_slice(&method.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes()); // mod time
            out.extend_from_slice(&0u16.to_le_bytes()); // mod date
            out.extend_from_slice(&crc.to_le_bytes());
            out.extend_from_slice(&comp_len.to_le_bytes());
            out.extend_from_slice(&raw_len.to_le_bytes());
            out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes()); // extra len
            out.extend_from_slice(name_bytes);
            out.extend_from_slice(&payload);

            // Central Directory Header
            cd.extend_from_slice(&ZIP_CD_SIG.to_le_bytes());
            cd.extend_from_slice(&20u16.to_le_bytes()); // version made by
            cd.extend_from_slice(&20u16.to_le_bytes()); // version needed
            cd.extend_from_slice(&flags.to_le_bytes());
            cd.extend_from_slice(&method.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&crc.to_le_bytes());
            cd.extend_from_slice(&comp_len.to_le_bytes());
            cd.extend_from_slice(&raw_len.to_le_bytes());
            cd.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes()); // extra
            cd.extend_from_slice(&0u16.to_le_bytes()); // comment
            cd.extend_from_slice(&0u16.to_le_bytes()); // disk start
            cd.extend_from_slice(&0u16.to_le_bytes()); // internal attrs
            cd.extend_from_slice(&0u32.to_le_bytes()); // external attrs
            cd.extend_from_slice(&local_offset.to_le_bytes());
            cd.extend_from_slice(name_bytes);
        }

        let cd_offset = out.len() as u32;
        let cd_size = cd.len() as u32;
        let count = self.entries.len() as u16;
        out.extend_from_slice(&cd);

        // End of Central Directory
        out.extend_from_slice(&ZIP_EOCD_SIG.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&count.to_le_bytes());
        out.extend_from_slice(&count.to_le_bytes());
        out.extend_from_slice(&cd_size.to_le_bytes());
        out.extend_from_slice(&cd_offset.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());

        Ok(out)
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let bytes = self.to_zip_bytes()?;
        fs::write(path, bytes).map_err(|e| format!("写入 {} 失败: {}", path.display(), e))
    }

    pub fn upsert_entry(&mut self, name: String, data: Vec<u8>) {
        let clean = sanitize_entry_name(&name);
        if clean.is_empty() {
            return;
        }
        if let Some(existing) = self.entries.iter_mut().find(|e| e.name == clean) {
            existing.data = data;
        } else {
            self.entries.push(RcEntry { name: clean, data });
            self.entries
                .sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
        }
    }

    pub fn remove_entry(&mut self, name: &str) -> bool {
        let before = self.entries.len();
        self.entries.retain(|e| e.name != name);
        self.entries.len() != before
    }

    pub fn rename_entry(&mut self, old_name: &str, new_name: &str) -> Result<String, String> {
        let clean = sanitize_entry_name(new_name);
        if clean.is_empty() {
            return Err("资源名称不能为空".to_string());
        }
        if clean == old_name {
            return Ok(clean);
        }
        if self.entries.iter().any(|e| e.name == clean) {
            return Err(format!("资源 \"{}\" 已存在", clean));
        }
        let Some(ent) = self.entries.iter_mut().find(|e| e.name == old_name) else {
            return Err("未找到要重命名的资源".to_string());
        };
        ent.name = clean.clone();
        self.entries
            .sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
        Ok(clean)
    }
}

/// 创建默认 .rc 资源包文件（含 compare-colors.txt / find-colors.txt / fonts.txt）
pub fn create_default_rc_file(path: &Path) -> Result<(), String> {
    RcArchive::new_default().save(path)
}
