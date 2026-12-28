use crate::ui::theme::{
    SYN_COMMENT, SYN_FUNC, SYN_IDENT, SYN_KEYWORD_CTRL, SYN_KEYWORD_DECL, SYN_MODULE, SYN_NUMBER,
    SYN_STRING,
};
use eframe::egui::{Color32, FontId, TextFormat, text::LayoutJob};

fn is_ctrl_keyword(w: &str) -> bool {
    matches!(
        w,
        "break"
            | "do"
            | "else"
            | "elseif"
            | "end"
            | "for"
            | "goto"
            | "if"
            | "in"
            | "repeat"
            | "return"
            | "then"
            | "until"
            | "while"
            | "switch"
            | "case"
            | "continue"
            | "defer"
    )
}

fn is_decl_keyword(w: &str) -> bool {
    matches!(
        w,
        "local"
            | "global"
            | "function"
            | "and"
            | "or"
            | "not"
            | "true"
            | "false"
            | "nil"
            | "nilptr"
            | "record"
            | "enum"
            | "union"
            | "pointer"
            | "integer"
            | "number"
            | "string"
            | "boolean"
            | "void"
            | "cint"
            | "csize"
            | "cstring"
            | "comptime"
            | "cimport"
            | "cinclude"
            | "nodecl"
            | "facultative"
    )
}

fn is_module_name(w: &str) -> bool {
    matches!(
        w,
        "images"
            | "ppocr"
            | "yolo"
            | "motion"
            | "vdisplay"
            | "uiacc"
            | "ui"
            | "app"
            | "device"
            | "files"
            | "system"
            | "utils"
            | "https"
            | "hud"
            | "media"
            | "ffi"
            | "string"
            | "table"
            | "math"
            | "os"
            | "io"
            | "Model"
            | "Brand"
            | "SdkInt"
            | "Release"
            | "CpuAbi"
            | "Device"
            | "Product"
            | "Hardware"
            | "Fingerprint"
            | "Serial"
    ) || w.starts_with("KEYCODE_")
}

fn is_autoplay_func(w: &str) -> bool {
    matches!(
        w,
        "Click"
            | "LongClick"
            | "Swipe"
            | "Swipe2"
            | "TouchDown"
            | "TouchMove"
            | "TouchUp"
            | "Click_uinput"
            | "LongClick_uinput"
            | "Swipe_uinput"
            | "Swipe2_uinput"
            | "TouchDown_uinput"
            | "TouchMove_uinput"
            | "TouchUp_uinput"
            | "Click_uhid"
            | "LongClick_uhid"
            | "Swipe_uhid"
            | "Swipe2_uhid"
            | "TouchDown_uhid"
            | "TouchMove_uhid"
            | "TouchUp_uhid"
            | "Home"
            | "Back"
            | "Recents"
            | "PowerDialog"
            | "Notifications"
            | "QuickSettings"
            | "VolumeUp"
            | "VolumeDown"
            | "Camera"
            | "KeyAction"
            | "KeyActionDown"
            | "KeyActionUp"
            | "sleep"
            | "Reset"
            | "DexPid"
            | "Launch"
            | "CurrentPackage"
            | "CurrentActivity"
            | "StartActivity"
            | "SendBroadcast"
            | "StartService"
            | "GetDisplayInfo"
            | "SetDisplayPower"
            | "GetBattery"
            | "WakeUp"
            | "KeepScreenOn"
            | "Write"
            | "Read"
            | "WriteBytes"
            | "ReadBytes"
            | "Append"
            | "AppendBytes"
            | "Copy"
            | "Move"
            | "Rename"
            | "Remove"
            | "Exists"
            | "EnsureDir"
            | "Create"
            | "IsFile"
            | "IsDir"
            | "ListDir"
            | "GetMd5"
            | "GetName"
            | "GetAppName"
            | "GetFileName"
            | "GetExtension"
            | "GetNameWithoutExtension"
            | "Path"
            | "print"
            | "require"
            | "pairs"
            | "ipairs"
            | "tostring"
            | "tonumber"
            | "pcall"
            | "error"
            | "WaitFor"
            | "FindOnce"
            | "Find"
            | "ClickCenter"
            | "SetText"
    )
}

pub fn highlight_lua(text: &str, font_size: f32) -> LayoutJob {
    highlight_lua_with_line_height(text, font_size, None)
}

pub fn highlight_lua_with_line_height(
    text: &str,
    font_size: f32,
    line_height: Option<f32>,
) -> LayoutJob {
    let mut job = LayoutJob::default();
    if let Some(lh) = line_height {
        job.first_row_min_height = lh;
    }
    let font_id = FontId::monospace(font_size);

    let append = |job: &mut LayoutJob, slice: &str, color: Color32, italics: bool| {
        if slice.is_empty() {
            return;
        }
        job.append(
            slice,
            0.0,
            TextFormat {
                font_id: font_id.clone(),
                color,
                italics,
                line_height,
                ..Default::default()
            },
        );
    };

    let bytes = text.as_bytes();
    let n = bytes.len();
    let mut i = 0;

    while i < n {
        // 注释
        if i + 1 < n && bytes[i] == b'-' && bytes[i + 1] == b'-' {
            let start = i;
            if i + 3 < n && bytes[i + 2] == b'[' && bytes[i + 3] == b'[' {
                i += 4;
                while i + 1 < n && !(bytes[i] == b']' && bytes[i + 1] == b']') {
                    i += 1;
                }
                i = (i + 2).min(n);
            } else {
                while i < n && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            append(&mut job, &text[start..i], SYN_COMMENT, false);
            continue;
        }

        // 长字符串 [[ ... ]]
        if i + 1 < n && bytes[i] == b'[' && bytes[i + 1] == b'[' {
            let start = i;
            i += 2;
            while i + 1 < n && !(bytes[i] == b']' && bytes[i + 1] == b']') {
                i += 1;
            }
            i = (i + 2).min(n);
            append(&mut job, &text[start..i], SYN_STRING, false);
            continue;
        }

        // 字符串
        if bytes[i] == b'"' || bytes[i] == b'\'' {
            let quote = bytes[i];
            let start = i;
            i += 1;
            while i < n {
                if bytes[i] == b'\\' && i + 1 < n {
                    i += 2;
                    continue;
                }
                if bytes[i] == quote || bytes[i] == b'\n' {
                    if bytes[i] == quote {
                        i += 1;
                    }
                    break;
                }
                i += 1;
            }
            append(&mut job, &text[start..i], SYN_STRING, false);
            continue;
        }

        // 数字
        if bytes[i].is_ascii_digit() {
            let start = i;
            if bytes[i] == b'0' && i + 1 < n && (bytes[i + 1] == b'x' || bytes[i + 1] == b'X') {
                i += 2;
                while i < n && bytes[i].is_ascii_hexdigit() {
                    i += 1;
                }
            } else {
                while i < n && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
                    i += 1;
                }
            }
            append(&mut job, &text[start..i], SYN_NUMBER, false);
            continue;
        }

        // 标识符
        if bytes[i].is_ascii_alphabetic() || bytes[i] == b'_' {
            let start = i;
            while i < n && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let word = &text[start..i];
            let next_is_call = i < n && (bytes[i] == b'(' || bytes[i] == b'"' || bytes[i] == b'{');
            let color = if is_ctrl_keyword(word) {
                SYN_KEYWORD_CTRL
            } else if is_decl_keyword(word) {
                SYN_KEYWORD_DECL
            } else if is_module_name(word) {
                SYN_MODULE
            } else if is_autoplay_func(word) || next_is_call {
                SYN_FUNC
            } else {
                SYN_IDENT
            };
            append(&mut job, word, color, false);
            continue;
        }

        let ch = text[i..].chars().next().unwrap();
        let next = i + ch.len_utf8();
        append(&mut job, &text[i..next], SYN_IDENT, false);
        i = next;
    }

    job
}

/// 针对 `.ui` / `.xml` 布局文件的轻量语法高亮（注释 / 声明 / 标签名 / 属性名 / 字符串值）
pub fn highlight_xml_with_line_height(
    text: &str,
    font_size: f32,
    line_height: Option<f32>,
) -> LayoutJob {
    let mut job = LayoutJob::default();
    if let Some(lh) = line_height {
        job.first_row_min_height = lh;
    }
    let font = FontId::monospace(font_size);

    let append = |job: &mut LayoutJob, slice: &str, color: Color32, italics: bool| {
        if slice.is_empty() {
            return;
        }
        job.append(
            slice,
            0.0,
            TextFormat {
                font_id: font.clone(),
                color,
                italics,
                line_height,
                ..Default::default()
            },
        );
    };

    let bytes = text.as_bytes();
    let n = bytes.len();
    let mut i = 0;

    while i < n {
        // XML 注释 <!-- ... -->
        if i + 3 < n && &bytes[i..i + 4] == b"<!--" {
            let start = i;
            i += 4;
            while i + 2 < n && &bytes[i..i + 3] != b"-->" {
                i += 1;
            }
            if i + 2 < n {
                i += 3;
            } else {
                i = n;
            }
            append(&mut job, &text[start..i], SYN_COMMENT, true);
            continue;
        }

        // XML 声明 <? ... ?>
        if i + 1 < n && bytes[i] == b'<' && bytes[i + 1] == b'?' {
            let start = i;
            i += 2;
            while i + 1 < n && &bytes[i..i + 2] != b"?>" {
                i += 1;
            }
            if i + 1 < n {
                i += 2;
            } else {
                i = n;
            }
            append(&mut job, &text[start..i], SYN_KEYWORD_DECL, false);
            continue;
        }

        // 标签块 <...> 或 </...>
        if bytes[i] == b'<' {
            let open_start = i;
            i += 1;
            if i < n && bytes[i] == b'/' {
                i += 1;
            }
            append(&mut job, &text[open_start..i], SYN_KEYWORD_CTRL, false);

            // 标签名
            let tag_start = i;
            while i < n
                && (bytes[i].is_ascii_alphanumeric()
                    || bytes[i] == b'_'
                    || bytes[i] == b'-'
                    || bytes[i] == b':')
            {
                i += 1;
            }
            append(&mut job, &text[tag_start..i], SYN_MODULE, false);

            // 标签内部属性直到 >
            while i < n && bytes[i] != b'>' {
                if bytes[i] == b'/' && i + 1 < n && bytes[i + 1] == b'>' {
                    append(&mut job, "/>", SYN_KEYWORD_CTRL, false);
                    i += 2;
                    break;
                }
                if bytes[i] == b'"' || bytes[i] == b'\'' {
                    let q = bytes[i];
                    let s = i;
                    i += 1;
                    while i < n && bytes[i] != q && bytes[i] != b'\n' {
                        i += 1;
                    }
                    if i < n && bytes[i] == q {
                        i += 1;
                    }
                    append(&mut job, &text[s..i], SYN_STRING, false);
                    continue;
                }
                if bytes[i].is_ascii_alphabetic() || bytes[i] == b'_' {
                    let a_start = i;
                    while i < n
                        && (bytes[i].is_ascii_alphanumeric()
                            || bytes[i] == b'_'
                            || bytes[i] == b'-'
                            || bytes[i] == b':')
                    {
                        i += 1;
                    }
                    append(&mut job, &text[a_start..i], SYN_FUNC, false);
                    continue;
                }
                if bytes[i] == b'=' {
                    append(&mut job, "=", SYN_KEYWORD_CTRL, false);
                    i += 1;
                    continue;
                }
                let ch = text[i..].chars().next().unwrap();
                let next = i + ch.len_utf8();
                append(&mut job, &text[i..next], SYN_IDENT, false);
                i = next;
            }
            if i < n && bytes[i] == b'>' {
                append(&mut job, ">", SYN_KEYWORD_CTRL, false);
                i += 1;
            }
            continue;
        }

        // 标签之间的纯文本内容
        let text_start = i;
        while i < n && bytes[i] != b'<' {
            let ch = text[i..].chars().next().unwrap();
            i += ch.len_utf8();
        }
        append(&mut job, &text[text_start..i], SYN_IDENT, false);
    }

    job
}
