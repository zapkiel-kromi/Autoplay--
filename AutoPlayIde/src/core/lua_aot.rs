//! AutoPlay 内置 Lua 5.1 / LuaJIT -> 混淆加密 C++20 AOT 编译器（方案 3：零虚拟机原生二进制）
//!
//! 特性：
//! 1. 纯 Rust 内置词法分析器 + 递归下降 AST 解析器 + C++20 代码生成器，零外部 Go/Python 依赖；
//! 2. 完整保留 Lua 词法闭包（所有 local 变量采用 shared_ptr<ApVal> 上值共享，闭包和 thread.start 永不悬空）；
//! 3. 四重防逆向保护：
//!    - 符号全量混淆（所有局部变量/函数名转为随机短代号）
//!    - 全部字符串常量编译期密钥流加密（ELF 内无任何明文业务字符串）
//!    - 平台 API 调用全部转为加密字节签名调用 libautoplay.so（ap_invoke_enc / ap_invoke_obj_enc）
//!    - 支持附加 OLLVM / Pluto 控制流平坦化编译参数（-mllvm -fla -mllvm -bcf -mllvm -sub）
//! 4. 自动静态打包项目内全部被 require() 引用的 .lua 模块，最终产物 100% 不含任何 .lua 文件与 LuaJIT 虚拟机。

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

const PLATFORM_MODULES: &[&str] = &[
    "motion", "device", "app", "files", "https", "system", "utils", "media", "images", "ppocr",
    "yolo", "uiacc", "hud", "vdisplay", "ui",
];

// ==================== 1. 词法分析器 ====================

#[derive(Debug, Clone, PartialEq)]
enum TokKind {
    Ident(String),
    Num(f64),
    Str(String),
    // Keywords
    And,
    Break,
    Do,
    Else,
    ElseIf,
    End,
    False,
    For,
    Function,
    Goto,
    If,
    In,
    Local,
    Nil,
    Not,
    Or,
    Repeat,
    Return,
    Then,
    True,
    Until,
    While,
    // Operators & Punctuators
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    Caret,
    Hash,
    EqEq,
    TildeEq,
    LtEq,
    GtEq,
    Lt,
    Gt,
    Eq,
    LParen,
    RParen,
    LBrace,
    RBrace,
    LBracket,
    RBracket,
    Semi,
    Colon,
    DoubleColon,
    Comma,
    Dot,
    DotDot,
    DotDotDot,
    Eof,
}

#[derive(Debug, Clone)]
struct Token {
    kind: TokKind,
    line: usize,
}

struct Lexer<'a> {
    src: &'a [u8],
    pos: usize,
    line: usize,
}

impl<'a> Lexer<'a> {
    fn new(src: &'a str) -> Self {
        let bytes = src.as_bytes();
        // 跳过 UTF-8 BOM
        let start = if bytes.len() >= 3 && bytes[0] == 0xEF && bytes[1] == 0xBB && bytes[2] == 0xBF
        {
            3
        } else {
            0
        };
        Self {
            src: bytes,
            pos: start,
            line: 1,
        }
    }

    fn peek(&self) -> Option<u8> {
        self.src.get(self.pos).copied()
    }

    fn peek_at(&self, off: usize) -> Option<u8> {
        self.src.get(self.pos + off).copied()
    }

    fn bump(&mut self) -> Option<u8> {
        let b = self.peek()?;
        self.pos += 1;
        if b == b'\n' {
            self.line += 1;
        }
        Some(b)
    }

    fn check_long_bracket(&self) -> Option<usize> {
        if self.peek() != Some(b'[') {
            return None;
        }
        let mut eqs = 0usize;
        while self.peek_at(1 + eqs) == Some(b'=') {
            eqs += 1;
        }
        if self.peek_at(1 + eqs) == Some(b'[') {
            Some(eqs)
        } else {
            None
        }
    }

    fn read_long_string(&mut self, eqs: usize) -> Result<String, String> {
        let start_line = self.line;
        // 跳过开头的 [===[
        for _ in 0..(eqs + 2) {
            self.bump();
        }
        // Lua 规定紧随开括号的第一个换行忽略
        if self.peek() == Some(b'\r') {
            self.bump();
            if self.peek() == Some(b'\n') {
                self.bump();
            }
        } else if self.peek() == Some(b'\n') {
            self.bump();
        }
        let mut out = Vec::new();
        while self.pos < self.src.len() {
            if self.peek() == Some(b']') {
                let mut ok = true;
                for k in 0..eqs {
                    if self.peek_at(1 + k) != Some(b'=') {
                        ok = false;
                        break;
                    }
                }
                if ok && self.peek_at(1 + eqs) == Some(b']') {
                    for _ in 0..(eqs + 2) {
                        self.bump();
                    }
                    return Ok(String::from_utf8_lossy(&out).into_owned());
                }
            }
            if let Some(b) = self.bump() {
                out.push(b);
            }
        }
        Err(format!("第 {} 行多行字符串/注释未闭合", start_line))
    }

    fn read_quoted_string(&mut self, quote: u8) -> Result<String, String> {
        let start_line = self.line;
        self.bump(); // skip quote
        let mut out: Vec<u8> = Vec::new();
        while let Some(b) = self.bump() {
            if b == quote {
                return Ok(String::from_utf8_lossy(&out).into_owned());
            }
            if b == b'\\' {
                let Some(e) = self.bump() else {
                    return Err(format!("第 {} 行字符串转义未完成", start_line));
                };
                match e {
                    b'a' => out.push(0x07),
                    b'b' => out.push(0x08),
                    b'f' => out.push(0x0C),
                    b'n' => out.push(b'\n'),
                    b'r' => out.push(b'\r'),
                    b't' => out.push(b'\t'),
                    b'v' => out.push(0x0B),
                    b'\\' => out.push(b'\\'),
                    b'"' => out.push(b'"'),
                    b'\'' => out.push(b'\''),
                    b'\n' => out.push(b'\n'),
                    b'\r' => {
                        if self.peek() == Some(b'\n') {
                            self.bump();
                        }
                        out.push(b'\n');
                    }
                    b'x' => {
                        let h1 = self.bump().unwrap_or(b'0');
                        let h2 = self.bump().unwrap_or(b'0');
                        let hex = [h1, h2];
                        if let Ok(s) = std::str::from_utf8(&hex) {
                            if let Ok(v) = u8::from_str_radix(s, 16) {
                                out.push(v);
                            }
                        }
                    }
                    b'0'..=b'9' => {
                        let mut val = (e - b'0') as u32;
                        for _ in 0..2 {
                            if let Some(d @ b'0'..=b'9') = self.peek() {
                                self.bump();
                                val = val * 10 + (d - b'0') as u32;
                            } else {
                                break;
                            }
                        }
                        out.push((val & 0xFF) as u8);
                    }
                    other => out.push(other),
                }
            } else {
                out.push(b);
            }
        }
        Err(format!("第 {} 行字符串未闭合", start_line))
    }

    fn tokenize(&mut self) -> Result<Vec<Token>, String> {
        let mut tokens = Vec::new();
        // 跳过 shebang
        if self.pos == 0 && self.src.starts_with(b"#!") {
            while let Some(b) = self.bump() {
                if b == b'\n' {
                    break;
                }
            }
        }
        loop {
            // 跳过空白与注释
            loop {
                while let Some(b) = self.peek() {
                    if b.is_ascii_whitespace() {
                        self.bump();
                    } else {
                        break;
                    }
                }
                if self.peek() == Some(b'-') && self.peek_at(1) == Some(b'-') {
                    self.bump();
                    self.bump();
                    if let Some(eqs) = self.check_long_bracket() {
                        let _ = self.read_long_string(eqs)?;
                    } else {
                        while let Some(b) = self.bump() {
                            if b == b'\n' {
                                break;
                            }
                        }
                    }
                    continue;
                }
                break;
            }

            let line = self.line;
            let Some(b) = self.peek() else {
                tokens.push(Token {
                    kind: TokKind::Eof,
                    line,
                });
                break;
            };

            if b == b'"' || b == b'\'' {
                let s = self.read_quoted_string(b)?;
                tokens.push(Token {
                    kind: TokKind::Str(s),
                    line,
                });
                continue;
            }
            if b == b'[' {
                if let Some(eqs) = self.check_long_bracket() {
                    let s = self.read_long_string(eqs)?;
                    tokens.push(Token {
                        kind: TokKind::Str(s),
                        line,
                    });
                    continue;
                }
            }
            if b.is_ascii_digit()
                || (b == b'.' && self.peek_at(1).map(|c| c.is_ascii_digit()).unwrap_or(false))
            {
                let start = self.pos;
                if b == b'0' && matches!(self.peek_at(1), Some(b'x' | b'X')) {
                    self.bump();
                    self.bump();
                    while self.peek().map(|c| c.is_ascii_hexdigit()).unwrap_or(false) {
                        self.bump();
                    }
                    let raw = std::str::from_utf8(&self.src[start + 2..self.pos]).unwrap_or("0");
                    // 跳过 LuaJIT ULL/LL 后缀
                    while matches!(self.peek(), Some(b'u' | b'U' | b'l' | b'L')) {
                        self.bump();
                    }
                    let v = u64::from_str_radix(raw, 16).unwrap_or(0) as f64;
                    tokens.push(Token {
                        kind: TokKind::Num(v),
                        line,
                    });
                } else {
                    while self.peek().map(|c| c.is_ascii_digit()).unwrap_or(false) {
                        self.bump();
                    }
                    if self.peek() == Some(b'.') && self.peek_at(1) != Some(b'.') {
                        self.bump();
                        while self.peek().map(|c| c.is_ascii_digit()).unwrap_or(false) {
                            self.bump();
                        }
                    }
                    if matches!(self.peek(), Some(b'e' | b'E')) {
                        self.bump();
                        if matches!(self.peek(), Some(b'+' | b'-')) {
                            self.bump();
                        }
                        while self.peek().map(|c| c.is_ascii_digit()).unwrap_or(false) {
                            self.bump();
                        }
                    }
                    let raw = std::str::from_utf8(&self.src[start..self.pos]).unwrap_or("0");
                    while matches!(self.peek(), Some(b'u' | b'U' | b'l' | b'L')) {
                        self.bump();
                    }
                    let v = raw.parse::<f64>().unwrap_or(0.0);
                    tokens.push(Token {
                        kind: TokKind::Num(v),
                        line,
                    });
                }
                continue;
            }
            if b.is_ascii_alphabetic() || b == b'_' {
                let start = self.pos;
                while self
                    .peek()
                    .map(|c| c.is_ascii_alphanumeric() || c == b'_')
                    .unwrap_or(false)
                {
                    self.bump();
                }
                let word = std::str::from_utf8(&self.src[start..self.pos]).unwrap_or("");
                let kind = match word {
                    "and" => TokKind::And,
                    "break" => TokKind::Break,
                    "do" => TokKind::Do,
                    "else" => TokKind::Else,
                    "elseif" => TokKind::ElseIf,
                    "end" => TokKind::End,
                    "false" => TokKind::False,
                    "for" => TokKind::For,
                    "function" => TokKind::Function,
                    "goto" => TokKind::Goto,
                    "if" => TokKind::If,
                    "in" => TokKind::In,
                    "local" => TokKind::Local,
                    "nil" => TokKind::Nil,
                    "not" => TokKind::Not,
                    "or" => TokKind::Or,
                    "repeat" => TokKind::Repeat,
                    "return" => TokKind::Return,
                    "then" => TokKind::Then,
                    "true" => TokKind::True,
                    "until" => TokKind::Until,
                    "while" => TokKind::While,
                    _ => TokKind::Ident(word.to_string()),
                };
                tokens.push(Token { kind, line });
                continue;
            }

            // 运算符与标点
            self.bump();
            let kind = match b {
                b'+' => TokKind::Plus,
                b'-' => TokKind::Minus,
                b'*' => TokKind::Star,
                b'/' => TokKind::Slash,
                b'%' => TokKind::Percent,
                b'^' => TokKind::Caret,
                b'#' => TokKind::Hash,
                b'(' => TokKind::LParen,
                b')' => TokKind::RParen,
                b'{' => TokKind::LBrace,
                b'}' => TokKind::RBrace,
                b'[' => TokKind::LBracket,
                b']' => TokKind::RBracket,
                b';' => TokKind::Semi,
                b',' => TokKind::Comma,
                b':' => {
                    if self.peek() == Some(b':') {
                        self.bump();
                        TokKind::DoubleColon
                    } else {
                        TokKind::Colon
                    }
                }
                b'=' => {
                    if self.peek() == Some(b'=') {
                        self.bump();
                        TokKind::EqEq
                    } else {
                        TokKind::Eq
                    }
                }
                b'~' => {
                    if self.peek() == Some(b'=') {
                        self.bump();
                        TokKind::TildeEq
                    } else {
                        return Err(format!("第 {} 行意外字符 '~'", line));
                    }
                }
                b'<' => {
                    if self.peek() == Some(b'=') {
                        self.bump();
                        TokKind::LtEq
                    } else {
                        TokKind::Lt
                    }
                }
                b'>' => {
                    if self.peek() == Some(b'=') {
                        self.bump();
                        TokKind::GtEq
                    } else {
                        TokKind::Gt
                    }
                }
                b'.' => {
                    if self.peek() == Some(b'.') {
                        self.bump();
                        if self.peek() == Some(b'.') {
                            self.bump();
                            TokKind::DotDotDot
                        } else {
                            TokKind::DotDot
                        }
                    } else {
                        TokKind::Dot
                    }
                }
                other => return Err(format!("第 {} 行无法识别字符 '{}'", line, other as char)),
            };
            tokens.push(Token { kind, line });
        }
        Ok(tokens)
    }
}

// ==================== 2. AST 定义 ====================

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UnOp {
    Neg,
    Not,
    Len,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Pow,
    Cat,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
}

#[derive(Debug, Clone)]
pub(crate) enum TableField {
    Array(Expr),
    KeyVal(Expr, Expr),
}

#[derive(Debug, Clone)]
pub(crate) enum Expr {
    Nil,
    Bool(bool),
    Num(f64),
    Str(String),
    VarArg,
    Ident(String),
    Table(Vec<TableField>),
    Func {
        params: Vec<String>,
        vararg: bool,
        body: Vec<Stmt>,
    },
    Unary {
        op: UnOp,
        expr: Box<Expr>,
    },
    Binary {
        op: BinOp,
        left: Box<Expr>,
        right: Box<Expr>,
    },
    Index {
        base: Box<Expr>,
        key: Box<Expr>,
    },
    Field {
        base: Box<Expr>,
        name: String,
    },
    Call {
        callee: Box<Expr>,
        args: Vec<Expr>,
    },
    MethodCall {
        base: Box<Expr>,
        method: String,
        args: Vec<Expr>,
    },
}

#[derive(Debug, Clone)]
pub(crate) enum Stmt {
    Local {
        names: Vec<String>,
        values: Vec<Expr>,
    },
    Assign {
        targets: Vec<Expr>,
        values: Vec<Expr>,
    },
    Call(Expr),
    Do(Vec<Stmt>),
    While {
        cond: Expr,
        body: Vec<Stmt>,
    },
    Repeat {
        body: Vec<Stmt>,
        cond: Expr,
    },
    If {
        branches: Vec<(Expr, Vec<Stmt>)>,
        else_body: Option<Vec<Stmt>>,
    },
    ForNum {
        var: String,
        start: Expr,
        stop: Expr,
        step: Option<Expr>,
        body: Vec<Stmt>,
    },
    ForIn {
        vars: Vec<String>,
        iters: Vec<Expr>,
        body: Vec<Stmt>,
    },
    FuncDecl {
        is_local: bool,
        path: Vec<String>,
        method: Option<String>,
        params: Vec<String>,
        vararg: bool,
        body: Vec<Stmt>,
    },
    Return(Vec<Expr>),
    Break,
}

// ==================== 3. 递归下降语法分析器 ====================

struct Parser {
    tokens: Vec<Token>,
    pos: usize,
}

impl Parser {
    fn new(tokens: Vec<Token>) -> Self {
        Self { tokens, pos: 0 }
    }

    fn cur(&self) -> &Token {
        &self.tokens[self.pos.min(self.tokens.len() - 1)]
    }

    fn kind(&self) -> &TokKind {
        &self.cur().kind
    }

    fn line(&self) -> usize {
        self.cur().line
    }

    fn bump(&mut self) -> Token {
        let t = self.cur().clone();
        if self.pos + 1 < self.tokens.len() {
            self.pos += 1;
        }
        t
    }

    fn expect(&mut self, expected: &TokKind) -> Result<(), String> {
        if self.kind() == expected {
            self.bump();
            Ok(())
        } else {
            Err(format!(
                "第 {} 行语法错误：期望 {:?}，实际为 {:?}",
                self.line(),
                expected,
                self.kind()
            ))
        }
    }

    fn expect_ident(&mut self) -> Result<String, String> {
        match self.kind().clone() {
            TokKind::Ident(s) => {
                self.bump();
                Ok(s)
            }
            other => Err(format!("第 {} 行期望标识符，实际为 {:?}", self.line(), other)),
        }
    }

    fn is_block_end(&self) -> bool {
        matches!(
            self.kind(),
            TokKind::End | TokKind::Else | TokKind::ElseIf | TokKind::Until | TokKind::Eof
        )
    }

    fn parse_block(&mut self) -> Result<Vec<Stmt>, String> {
        let mut stmts = Vec::new();
        while !self.is_block_end() {
            while self.kind() == &TokKind::Semi {
                self.bump();
            }
            if self.is_block_end() {
                break;
            }
            if self.kind() == &TokKind::Return {
                self.bump();
                let mut vals = Vec::new();
                if !self.is_block_end() && self.kind() != &TokKind::Semi {
                    vals = self.parse_expr_list()?;
                }
                if self.kind() == &TokKind::Semi {
                    self.bump();
                }
                stmts.push(Stmt::Return(vals));
                break;
            }
            stmts.push(self.parse_stmt()?);
        }
        Ok(stmts)
    }

    fn parse_stmt(&mut self) -> Result<Stmt, String> {
        match self.kind().clone() {
            TokKind::Local => {
                self.bump();
                if self.kind() == &TokKind::Function {
                    self.bump();
                    let name = self.expect_ident()?;
                    let (params, vararg, body) = self.parse_func_body()?;
                    Ok(Stmt::FuncDecl {
                        is_local: true,
                        path: vec![name],
                        method: None,
                        params,
                        vararg,
                        body,
                    })
                } else {
                    let mut names = vec![self.expect_ident()?];
                    while self.kind() == &TokKind::Comma {
                        self.bump();
                        names.push(self.expect_ident()?);
                    }
                    let values = if self.kind() == &TokKind::Eq {
                        self.bump();
                        self.parse_expr_list()?
                    } else {
                        Vec::new()
                    };
                    Ok(Stmt::Local { names, values })
                }
            }
            TokKind::Function => {
                self.bump();
                let mut path = vec![self.expect_ident()?];
                while self.kind() == &TokKind::Dot {
                    self.bump();
                    path.push(self.expect_ident()?);
                }
                let method = if self.kind() == &TokKind::Colon {
                    self.bump();
                    Some(self.expect_ident()?)
                } else {
                    None
                };
                let (params, vararg, body) = self.parse_func_body()?;
                Ok(Stmt::FuncDecl {
                    is_local: false,
                    path,
                    method,
                    params,
                    vararg,
                    body,
                })
            }
            TokKind::Do => {
                self.bump();
                let body = self.parse_block()?;
                self.expect(&TokKind::End)?;
                Ok(Stmt::Do(body))
            }
            TokKind::While => {
                self.bump();
                let cond = self.parse_expr()?;
                self.expect(&TokKind::Do)?;
                let body = self.parse_block()?;
                self.expect(&TokKind::End)?;
                Ok(Stmt::While { cond, body })
            }
            TokKind::Repeat => {
                self.bump();
                let body = self.parse_block()?;
                self.expect(&TokKind::Until)?;
                let cond = self.parse_expr()?;
                Ok(Stmt::Repeat { body, cond })
            }
            TokKind::If => {
                self.bump();
                let mut branches = Vec::new();
                let cond = self.parse_expr()?;
                self.expect(&TokKind::Then)?;
                let body = self.parse_block()?;
                branches.push((cond, body));
                while self.kind() == &TokKind::ElseIf {
                    self.bump();
                    let c = self.parse_expr()?;
                    self.expect(&TokKind::Then)?;
                    let b = self.parse_block()?;
                    branches.push((c, b));
                }
                let else_body = if self.kind() == &TokKind::Else {
                    self.bump();
                    Some(self.parse_block()?)
                } else {
                    None
                };
                self.expect(&TokKind::End)?;
                Ok(Stmt::If {
                    branches,
                    else_body,
                })
            }
            TokKind::For => {
                self.bump();
                let first_var = self.expect_ident()?;
                if self.kind() == &TokKind::Eq {
                    self.bump();
                    let start = self.parse_expr()?;
                    self.expect(&TokKind::Comma)?;
                    let stop = self.parse_expr()?;
                    let step = if self.kind() == &TokKind::Comma {
                        self.bump();
                        Some(self.parse_expr()?)
                    } else {
                        None
                    };
                    self.expect(&TokKind::Do)?;
                    let body = self.parse_block()?;
                    self.expect(&TokKind::End)?;
                    Ok(Stmt::ForNum {
                        var: first_var,
                        start,
                        stop,
                        step,
                        body,
                    })
                } else {
                    let mut vars = vec![first_var];
                    while self.kind() == &TokKind::Comma {
                        self.bump();
                        vars.push(self.expect_ident()?);
                    }
                    self.expect(&TokKind::In)?;
                    let iters = self.parse_expr_list()?;
                    self.expect(&TokKind::Do)?;
                    let body = self.parse_block()?;
                    self.expect(&TokKind::End)?;
                    Ok(Stmt::ForIn { vars, iters, body })
                }
            }
            TokKind::Break => {
                self.bump();
                Ok(Stmt::Break)
            }
            TokKind::Goto => {
                self.bump();
                let _ = self.expect_ident()?;
                Ok(Stmt::Do(Vec::new()))
            }
            TokKind::DoubleColon => {
                self.bump();
                let _ = self.expect_ident()?;
                self.expect(&TokKind::DoubleColon)?;
                Ok(Stmt::Do(Vec::new()))
            }
            _ => {
                let first = self.parse_suffixed_expr()?;
                if self.kind() == &TokKind::Eq || self.kind() == &TokKind::Comma {
                    let mut targets = vec![first];
                    while self.kind() == &TokKind::Comma {
                        self.bump();
                        targets.push(self.parse_suffixed_expr()?);
                    }
                    self.expect(&TokKind::Eq)?;
                    let values = self.parse_expr_list()?;
                    Ok(Stmt::Assign { targets, values })
                } else {
                    Ok(Stmt::Call(first))
                }
            }
        }
    }

    fn parse_func_body(&mut self) -> Result<(Vec<String>, bool, Vec<Stmt>), String> {
        self.expect(&TokKind::LParen)?;
        let mut params = Vec::new();
        let mut vararg = false;
        if self.kind() != &TokKind::RParen {
            loop {
                if self.kind() == &TokKind::DotDotDot {
                    self.bump();
                    vararg = true;
                    break;
                }
                params.push(self.expect_ident()?);
                if self.kind() == &TokKind::Comma {
                    self.bump();
                } else {
                    break;
                }
            }
        }
        self.expect(&TokKind::RParen)?;
        let body = self.parse_block()?;
        self.expect(&TokKind::End)?;
        Ok((params, vararg, body))
    }

    fn parse_expr_list(&mut self) -> Result<Vec<Expr>, String> {
        let mut out = vec![self.parse_expr()?];
        while self.kind() == &TokKind::Comma {
            self.bump();
            out.push(self.parse_expr()?);
        }
        Ok(out)
    }

    fn parse_expr(&mut self) -> Result<Expr, String> {
        self.parse_sub_expr(1)
    }

    fn binop_prec(k: &TokKind) -> Option<(BinOp, u8, u8)> {
        match k {
            TokKind::Or => Some((BinOp::Or, 1, 1)),
            TokKind::And => Some((BinOp::And, 2, 2)),
            TokKind::Lt => Some((BinOp::Lt, 3, 3)),
            TokKind::Gt => Some((BinOp::Gt, 3, 3)),
            TokKind::LtEq => Some((BinOp::Le, 3, 3)),
            TokKind::GtEq => Some((BinOp::Ge, 3, 3)),
            TokKind::TildeEq => Some((BinOp::Ne, 3, 3)),
            TokKind::EqEq => Some((BinOp::Eq, 3, 3)),
            TokKind::DotDot => Some((BinOp::Cat, 5, 4)), // 右结合
            TokKind::Plus => Some((BinOp::Add, 6, 6)),
            TokKind::Minus => Some((BinOp::Sub, 6, 6)),
            TokKind::Star => Some((BinOp::Mul, 7, 7)),
            TokKind::Slash => Some((BinOp::Div, 7, 7)),
            TokKind::Percent => Some((BinOp::Mod, 7, 7)),
            TokKind::Caret => Some((BinOp::Pow, 10, 9)), // 右结合
            _ => None,
        }
    }

    fn parse_sub_expr(&mut self, min_prec: u8) -> Result<Expr, String> {
        let mut left = match self.kind() {
            TokKind::Minus => {
                self.bump();
                let e = self.parse_sub_expr(8)?;
                Expr::Unary {
                    op: UnOp::Neg,
                    expr: Box::new(e),
                }
            }
            TokKind::Not => {
                self.bump();
                let e = self.parse_sub_expr(8)?;
                Expr::Unary {
                    op: UnOp::Not,
                    expr: Box::new(e),
                }
            }
            TokKind::Hash => {
                self.bump();
                let e = self.parse_sub_expr(8)?;
                Expr::Unary {
                    op: UnOp::Len,
                    expr: Box::new(e),
                }
            }
            _ => self.parse_simple_expr()?,
        };

        while let Some((op, lprec, rprec)) = Self::binop_prec(self.kind()) {
            if lprec < min_prec {
                break;
            }
            self.bump();
            let right = self.parse_sub_expr(rprec)?;
            left = Expr::Binary {
                op,
                left: Box::new(left),
                right: Box::new(right),
            };
        }
        Ok(left)
    }

    fn parse_simple_expr(&mut self) -> Result<Expr, String> {
        match self.kind().clone() {
            TokKind::Nil => {
                self.bump();
                Ok(Expr::Nil)
            }
            TokKind::True => {
                self.bump();
                Ok(Expr::Bool(true))
            }
            TokKind::False => {
                self.bump();
                Ok(Expr::Bool(false))
            }
            TokKind::Num(v) => {
                self.bump();
                Ok(Expr::Num(v))
            }
            TokKind::Str(s) => {
                self.bump();
                Ok(Expr::Str(s))
            }
            TokKind::DotDotDot => {
                self.bump();
                Ok(Expr::VarArg)
            }
            TokKind::LBrace => self.parse_table_ctor(),
            TokKind::Function => {
                self.bump();
                let (params, vararg, body) = self.parse_func_body()?;
                Ok(Expr::Func {
                    params,
                    vararg,
                    body,
                })
            }
            _ => self.parse_suffixed_expr(),
        }
    }

    fn parse_suffixed_expr(&mut self) -> Result<Expr, String> {
        let mut expr = match self.kind().clone() {
            TokKind::Ident(s) => {
                self.bump();
                Expr::Ident(s)
            }
            TokKind::LParen => {
                self.bump();
                let e = self.parse_expr()?;
                self.expect(&TokKind::RParen)?;
                e
            }
            other => {
                return Err(format!(
                    "第 {} 行意外的表达式起始符号 {:?}",
                    self.line(),
                    other
                ))
            }
        };

        loop {
            match self.kind().clone() {
                TokKind::Dot => {
                    self.bump();
                    let name = self.expect_ident()?;
                    expr = Expr::Field {
                        base: Box::new(expr),
                        name,
                    };
                }
                TokKind::LBracket => {
                    self.bump();
                    let key = self.parse_expr()?;
                    self.expect(&TokKind::RBracket)?;
                    expr = Expr::Index {
                        base: Box::new(expr),
                        key: Box::new(key),
                    };
                }
                TokKind::Colon => {
                    self.bump();
                    let method = self.expect_ident()?;
                    let args = self.parse_call_args()?;
                    expr = Expr::MethodCall {
                        base: Box::new(expr),
                        method,
                        args,
                    };
                }
                TokKind::LParen | TokKind::LBrace | TokKind::Str(_) => {
                    let args = self.parse_call_args()?;
                    expr = Expr::Call {
                        callee: Box::new(expr),
                        args,
                    };
                }
                _ => break,
            }
        }
        Ok(expr)
    }

    fn parse_call_args(&mut self) -> Result<Vec<Expr>, String> {
        match self.kind().clone() {
            TokKind::LParen => {
                self.bump();
                let args = if self.kind() == &TokKind::RParen {
                    Vec::new()
                } else {
                    self.parse_expr_list()?
                };
                self.expect(&TokKind::RParen)?;
                Ok(args)
            }
            TokKind::LBrace => Ok(vec![self.parse_table_ctor()?]),
            TokKind::Str(s) => {
                self.bump();
                Ok(vec![Expr::Str(s)])
            }
            other => Err(format!("第 {} 行期望函数调用参数，实际为 {:?}", self.line(), other)),
        }
    }

    fn parse_table_ctor(&mut self) -> Result<Expr, String> {
        self.expect(&TokKind::LBrace)?;
        let mut fields = Vec::new();
        while self.kind() != &TokKind::RBrace {
            if self.kind() == &TokKind::LBracket {
                self.bump();
                let k = self.parse_expr()?;
                self.expect(&TokKind::RBracket)?;
                self.expect(&TokKind::Eq)?;
                let v = self.parse_expr()?;
                fields.push(TableField::KeyVal(k, v));
            } else if let TokKind::Ident(name) = self.kind().clone() {
                if self.tokens.get(self.pos + 1).map(|t| &t.kind) == Some(&TokKind::Eq) {
                    self.bump();
                    self.bump();
                    let v = self.parse_expr()?;
                    fields.push(TableField::KeyVal(Expr::Str(name), v));
                } else {
                    fields.push(TableField::Array(self.parse_expr()?));
                }
            } else {
                fields.push(TableField::Array(self.parse_expr()?));
            }
            if matches!(self.kind(), TokKind::Comma | TokKind::Semi) {
                self.bump();
            } else {
                break;
            }
        }
        self.expect(&TokKind::RBrace)?;
        Ok(Expr::Table(fields))
    }
}

// ==================== 4. 混淆加密 C++20 代码生成器 ====================

fn encrypt_bytes(plain: &[u8], key: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity(plain.len());
    let mut st = key ^ 0xA5C3_9147u32;
    for (i, &b) in plain.iter().enumerate() {
        st = st.wrapping_mul(1_664_525u32).wrapping_add(1_013_904_223u32);
        let k = ((st >> 16) as u8) ^ ((i as u32).wrapping_mul(31).wrapping_add(0x5A) as u8);
        out.push(b ^ k);
    }
    out
}

struct Codegen {
    rng: u64,
    scopes: Vec<HashMap<String, String>>,
    var_seq: usize,
    str_seq: usize,
    str_decls: String,
    body: String,
    indent: usize,
    obfuscate_symbols: bool,
    encrypt_strings: bool,
    flatten_cfg: bool,
}

impl Codegen {
    fn new(seed: u64, obfuscate_symbols: bool, encrypt_strings: bool, flatten_cfg: bool) -> Self {
        Self {
            rng: seed ^ 0x9E37_79B9_7F4A_7C15u64,
            scopes: vec![HashMap::new()],
            var_seq: 0,
            str_seq: 0,
            str_decls: String::new(),
            body: String::new(),
            indent: 1,
            obfuscate_symbols,
            encrypt_strings,
            flatten_cfg,
        }
    }

    fn next_u32(&mut self) -> u32 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 7;
        self.rng ^= self.rng << 17;
        (self.rng >> 16) as u32
    }

    fn fresh_var(&mut self, orig: &str) -> String {
        self.var_seq += 1;
        if self.obfuscate_symbols {
            let h = self.next_u32() & 0xFFFF;
            format!("v_{:x}_{:x}", self.var_seq, h)
        } else {
            let safe: String = orig
                .chars()
                .map(|c| if c.is_ascii_alphanumeric() || c == '_' { c } else { '_' })
                .collect();
            format!("l_{}_{}", safe, self.var_seq)
        }
    }

    fn fresh_tmp(&mut self) -> String {
        self.var_seq += 1;
        format!("t_{:x}", self.var_seq)
    }

    fn lookup_local(&self, name: &str) -> Option<String> {
        for sc in self.scopes.iter().rev() {
            if let Some(m) = sc.get(name) {
                return Some(m.clone());
            }
        }
        None
    }

    fn declare_local(&mut self, name: &str) -> String {
        let cpp = self.fresh_var(name);
        if let Some(top) = self.scopes.last_mut() {
            top.insert(name.to_string(), cpp.clone());
        }
        cpp
    }

    fn emit_enc_blob(&mut self, plain: &str) -> (String, usize, u32) {
        self.str_seq += 1;
        let sym = format!("kS_{}", self.str_seq);
        let key = self.next_u32() | 1;
        let bytes = plain.as_bytes();
        let enc = encrypt_bytes(bytes, key);
        self.str_decls.push_str(&format!("static const uint8_t {}[] = {{", sym));
        if enc.is_empty() {
            self.str_decls.push('0');
        } else {
            for (i, b) in enc.iter().enumerate() {
                if i > 0 {
                    self.str_decls.push(',');
                }
                self.str_decls.push_str(&format!("0x{:02x}", b));
            }
        }
        self.str_decls.push_str("};\n");
        (sym, bytes.len(), key)
    }

    fn emit_str_cpp(&mut self, plain: &str) -> String {
        if self.encrypt_strings {
            let (sym, len, key) = self.emit_enc_blob(plain);
            format!("decStr({}, {}u, 0x{:08x}u)", sym, len, key)
        } else {
            let mut esc = String::from("std::string(\"");
            for b in plain.as_bytes() {
                match b {
                    b'\\' => esc.push_str("\\\\"),
                    b'"' => esc.push_str("\\\""),
                    b'\n' => esc.push_str("\\n"),
                    b'\r' => esc.push_str("\\r"),
                    b'\t' => esc.push_str("\\t"),
                    0x20..=0x7E => esc.push(*b as char),
                    other => esc.push_str(&format!("\\x{:02x}", other)),
                }
            }
            esc.push_str(&format!("\", {}u)", plain.len()));
            esc
        }
    }

    fn pad(&self) -> String {
        "    ".repeat(self.indent)
    }

    fn emit_line(&mut self, line: &str) {
        let p = self.pad();
        self.body.push_str(&p);
        self.body.push_str(line);
        self.body.push('\n');
    }

    fn emit_block(&mut self, stmts: &[Stmt]) {
        self.scopes.push(HashMap::new());
        for s in stmts {
            self.emit_stmt(s);
        }
        self.scopes.pop();
    }

    /// 内置高强度控制流平坦化（状态机 switch 打散 + 不透明谓词虚假分支 + 随机化状态码）
    fn emit_flattened_stmts(&mut self, stmts: &[Stmt]) {
        if !self.flatten_cfg || stmts.len() < 2 {
            for s in stmts {
                self.emit_stmt(s);
            }
            return;
        }

        // 1. 预提升本块顶层所有 local 变量声明，确保跨 switch case 合法可见
        let mut hoisted: HashMap<usize, Vec<String>> = HashMap::new();
        for (idx, s) in stmts.iter().enumerate() {
            match s {
                Stmt::Local { names, .. } => {
                    let mut cnames = Vec::with_capacity(names.len());
                    for n in names {
                        let v = self.declare_local(n);
                        self.emit_line(&format!("auto {} = std::make_shared<ApVal>(ApVal::nil());", v));
                        cnames.push(v);
                    }
                    hoisted.insert(idx, cnames);
                }
                Stmt::FuncDecl {
                    is_local: true,
                    path,
                    method: None,
                    ..
                } if path.len() == 1 => {
                    let v = self.declare_local(&path[0]);
                    self.emit_line(&format!("auto {} = std::make_shared<ApVal>(ApVal::nil());", v));
                    hoisted.insert(idx, vec![v]);
                }
                _ => {}
            }
        }

        // 2. 为每条语句分配不重复的随机 32 位状态 ID + 2 个虚假诱饵状态
        let n = stmts.len();
        let mut used_ids: HashSet<u32> = HashSet::new();
        let mut alloc_id = |cg: &mut Self| -> u32 {
            loop {
                let id = cg.next_u32() | 0x1001_0001u32;
                if used_ids.insert(id) {
                    return id;
                }
            }
        };
        let mut state_ids: Vec<u32> = Vec::with_capacity(n + 1);
        for _ in 0..=n {
            state_ids.push(alloc_id(self));
        }
        let end_id = state_ids[n];
        let decoy1 = alloc_id(self);
        let decoy2 = alloc_id(self);
        let xor_mask = self.next_u32() | 0x0101_0101u32;

        // 3. 逐条生成每个状态的执行体
        let mut cases: Vec<(u32, String)> = Vec::with_capacity(n + 2);
        let saved_body = std::mem::take(&mut self.body);
        let saved_indent = self.indent;
        self.indent = saved_indent + 2;

        for (idx, s) in stmts.iter().enumerate() {
            self.body.clear();
            let next_id = state_ids[idx + 1];
            let seed = self.next_u32();
            let decoy_pick = if idx % 2 == 0 { decoy1 } else { decoy2 };

            if let Some(cnames) = hoisted.get(&idx) {
                match s {
                    Stmt::Local { values, .. } => {
                        if cnames.len() == 1 {
                            let rhs = if values.is_empty() {
                                "ApVal::nil()".to_string()
                            } else {
                                self.emit_expr_val(&values[0])
                            };
                            self.emit_line(&format!("*{} = {};", cnames[0], rhs));
                        } else if values.len() == 1 {
                            let m = self.emit_expr_multi(&values[0]);
                            let tmp = self.fresh_tmp();
                            self.emit_line(&format!("ApMulti {} = {};", tmp, m));
                            for (i, cv) in cnames.iter().enumerate() {
                                self.emit_line(&format!("*{} = {}.at({});", cv, tmp, i));
                            }
                        } else {
                            let mut evals = Vec::with_capacity(values.len());
                            for val in values {
                                evals.push(self.emit_expr_val(val));
                            }
                            for (i, cv) in cnames.iter().enumerate() {
                                let rhs = evals
                                    .get(i)
                                    .cloned()
                                    .unwrap_or_else(|| "ApVal::nil()".to_string());
                                self.emit_line(&format!("*{} = {};", cv, rhs));
                            }
                        }
                    }
                    Stmt::FuncDecl {
                        params,
                        vararg,
                        body,
                        ..
                    } => {
                        let fn_expr = self.emit_lambda(params, *vararg, body);
                        self.emit_line(&format!("*{} = {};", cnames[0], fn_expr));
                    }
                    _ => {}
                }
            } else {
                self.emit_stmt(s);
            }

            if !matches!(s, Stmt::Return(_)) {
                self.emit_line(&format!(
                    "_ap_st = opaqueNext(0x{:08x}u, 0x{:08x}u, 0x{:08x}u);",
                    next_id, decoy_pick, seed
                ));
            }
            cases.push((state_ids[idx], std::mem::take(&mut self.body)));
        }

        // 注入 2 个虚假诱饵状态块（干扰静态反编译控制流分析）
        let d1_seed = self.next_u32();
        let d1_body = format!(
            "{}volatile uint32_t _d = 0x{:08x}u; _d = (_d * 33u) ^ 0x{:08x}u; _ap_st = opaqueNext(0x{:08x}u, 0x{:08x}u, _d);\n",
            "    ".repeat(saved_indent + 2),
            d1_seed,
            xor_mask,
            end_id,
            state_ids[0]
        );
        cases.push((decoy1, d1_body));

        let d2_seed = self.next_u32();
        let d2_body = format!(
            "{}volatile uint32_t _d = 0x{:08x}u; _d ^= (_d >> 7); _ap_st = opaqueNext(0x{:08x}u, 0x{:08x}u, _d);\n",
            "    ".repeat(saved_indent + 2),
            d2_seed,
            state_ids[n / 2],
            end_id
        );
        cases.push((decoy2, d2_body));

        self.body = saved_body;
        self.indent = saved_indent;

        // 4. Fisher-Yates 随机打乱 switch case 顺序
        for i in (1..cases.len()).rev() {
            let j = (self.next_u32() as usize) % (i + 1);
            cases.swap(i, j);
        }

        // 5. 输出平坦化状态机
        self.emit_line(&format!("uint32_t _ap_st = 0x{:08x}u;", state_ids[0]));
        self.emit_line(&format!("while (_ap_st != 0x{:08x}u) {{", end_id));
        self.indent += 1;
        self.emit_line(&format!("switch (_ap_st ^ 0x{:08x}u) {{", xor_mask));
        self.indent += 1;
        for (sid, cbody) in cases {
            self.emit_line(&format!("case 0x{:08x}u: {{", sid ^ xor_mask));
            self.body.push_str(&cbody);
            self.emit_line("    break;");
            self.emit_line("}");
        }
        self.emit_line(&format!("default: _ap_st = 0x{:08x}u; break;", end_id));
        self.indent -= 1;
        self.emit_line("}");
        self.indent -= 1;
        self.emit_line("}");
    }

    fn emit_stmt(&mut self, stmt: &Stmt) {
        match stmt {
            Stmt::Local { names, values } => {
                if names.len() == 1 {
                    let init = if values.is_empty() {
                        "ApVal::nil()".to_string()
                    } else {
                        self.emit_expr_val(&values[0])
                    };
                    let v = self.declare_local(&names[0]);
                    self.emit_line(&format!("auto {} = std::make_shared<ApVal>({});", v, init));
                } else if values.len() == 1 {
                    let multi = self.emit_expr_multi(&values[0]);
                    let tmp = self.fresh_tmp();
                    self.emit_line(&format!("ApMulti {} = {};", tmp, multi));
                    for (i, n) in names.iter().enumerate() {
                        let v = self.declare_local(n);
                        self.emit_line(&format!(
                            "auto {} = std::make_shared<ApVal>({}.at({}));",
                            v, tmp, i
                        ));
                    }
                } else {
                    let mut evals = Vec::with_capacity(values.len());
                    for val in values {
                        evals.push(self.emit_expr_val(val));
                    }
                    for (i, n) in names.iter().enumerate() {
                        let v = self.declare_local(n);
                        let rhs = evals
                            .get(i)
                            .cloned()
                            .unwrap_or_else(|| "ApVal::nil()".to_string());
                        self.emit_line(&format!("auto {} = std::make_shared<ApVal>({});", v, rhs));
                    }
                }
            }
            Stmt::Assign { targets, values } => {
                if targets.len() == 1 {
                    let rhs = if values.is_empty() {
                        "ApVal::nil()".to_string()
                    } else {
                        self.emit_expr_val(&values[0])
                    };
                    self.emit_assign_target(&targets[0], &rhs);
                } else if values.len() == 1 {
                    let tmp = self.fresh_tmp();
                    let multi = self.emit_expr_multi(&values[0]);
                    self.emit_line(&format!("ApMulti {} = {};", tmp, multi));
                    for (i, t) in targets.iter().enumerate() {
                        self.emit_assign_target(t, &format!("{}.at({})", tmp, i));
                    }
                } else {
                    let mut tmps = Vec::with_capacity(targets.len());
                    for i in 0..targets.len() {
                        let tmp = self.fresh_tmp();
                        let rhs = values
                            .get(i)
                            .map(|v| self.emit_expr_val(v))
                            .unwrap_or_else(|| "ApVal::nil()".to_string());
                        self.emit_line(&format!("ApVal {} = {};", tmp, rhs));
                        tmps.push(tmp);
                    }
                    for (t, tmp) in targets.iter().zip(tmps.iter()) {
                        self.emit_assign_target(t, tmp);
                    }
                }
            }
            Stmt::Call(expr) => {
                let c = self.emit_expr_multi(expr);
                self.emit_line(&format!("(void)({});", c));
            }
            Stmt::Do(stmts) => {
                self.emit_line("{");
                self.indent += 1;
                self.emit_block(stmts);
                self.indent -= 1;
                self.emit_line("}");
            }
            Stmt::While { cond, body } => {
                let c = self.emit_expr_val(cond);
                self.emit_line(&format!("while (({}).truthy()) {{", c));
                self.indent += 1;
                self.emit_block(body);
                self.indent -= 1;
                self.emit_line("}");
            }
            Stmt::Repeat { body, cond } => {
                self.emit_line("for (;;) {");
                self.indent += 1;
                self.scopes.push(HashMap::new());
                for s in body {
                    self.emit_stmt(s);
                }
                let c = self.emit_expr_val(cond);
                self.emit_line(&format!("if (({}).truthy()) break;", c));
                self.scopes.pop();
                self.indent -= 1;
                self.emit_line("}");
            }
            Stmt::If {
                branches,
                else_body,
            } => {
                for (i, (cond, body)) in branches.iter().enumerate() {
                    let c = self.emit_expr_val(cond);
                    if i == 0 {
                        self.emit_line(&format!("if (({}).truthy()) {{", c));
                    } else {
                        self.emit_line(&format!("}} else if (({}).truthy()) {{", c));
                    }
                    self.indent += 1;
                    self.emit_block(body);
                    self.indent -= 1;
                }
                if let Some(eb) = else_body {
                    self.emit_line("} else {");
                    self.indent += 1;
                    self.emit_block(eb);
                    self.indent -= 1;
                }
                self.emit_line("}");
            }
            Stmt::ForNum {
                var,
                start,
                stop,
                step,
                body,
            } => {
                let s_expr = self.emit_expr_val(start);
                let e_expr = self.emit_expr_val(stop);
                let st_expr = step
                    .as_ref()
                    .map(|x| self.emit_expr_val(x))
                    .unwrap_or_else(|| "ApVal::num(1)".to_string());
                let t_cur = self.fresh_tmp();
                let t_end = self.fresh_tmp();
                let t_step = self.fresh_tmp();
                self.emit_line("{");
                self.indent += 1;
                self.emit_line(&format!("double {} = ({}).toNum();", t_cur, s_expr));
                self.emit_line(&format!("double {} = ({}).toNum();", t_end, e_expr));
                self.emit_line(&format!("double {} = ({}).toNum();", t_step, st_expr));
                self.emit_line(&format!(
                    "for (; ({} >= 0.0 ? {} <= {} : {} >= {}); {} += {}) {{",
                    t_step, t_cur, t_end, t_cur, t_end, t_cur, t_step
                ));
                self.indent += 1;
                self.scopes.push(HashMap::new());
                let lv = self.declare_local(var);
                self.emit_line(&format!(
                    "auto {} = std::make_shared<ApVal>(ApVal::num({}));",
                    lv, t_cur
                ));
                for s in body {
                    self.emit_stmt(s);
                }
                self.scopes.pop();
                self.indent -= 1;
                self.emit_line("}");
                self.indent -= 1;
                self.emit_line("}");
            }
            Stmt::ForIn { vars, iters, body } => {
                let t_it = self.fresh_tmp();
                let t_fn = self.fresh_tmp();
                let t_st = self.fresh_tmp();
                let t_var = self.fresh_tmp();
                let t_res = self.fresh_tmp();
                self.emit_line("{");
                self.indent += 1;
                if iters.len() == 1 {
                    let m = self.emit_expr_multi(&iters[0]);
                    self.emit_line(&format!("ApMulti {} = {};", t_it, m));
                    self.emit_line(&format!("ApVal {} = {}.at(0);", t_fn, t_it));
                    self.emit_line(&format!("ApVal {} = {}.at(1);", t_st, t_it));
                    self.emit_line(&format!("ApVal {} = {}.at(2);", t_var, t_it));
                } else {
                    let e0 = iters
                        .get(0)
                        .map(|e| self.emit_expr_val(e))
                        .unwrap_or_else(|| "ApVal::nil()".to_string());
                    let e1 = iters
                        .get(1)
                        .map(|e| self.emit_expr_val(e))
                        .unwrap_or_else(|| "ApVal::nil()".to_string());
                    let e2 = iters
                        .get(2)
                        .map(|e| self.emit_expr_val(e))
                        .unwrap_or_else(|| "ApVal::nil()".to_string());
                    self.emit_line(&format!("ApVal {} = {};", t_fn, e0));
                    self.emit_line(&format!("ApVal {} = {};", t_st, e1));
                    self.emit_line(&format!("ApVal {} = {};", t_var, e2));
                }
                self.emit_line("for (;;) {");
                self.indent += 1;
                self.emit_line(&format!(
                    "ApMulti {} = {}.call({{{}, {}}});",
                    t_res, t_fn, t_st, t_var
                ));
                self.emit_line(&format!("{} = {}.at(0);", t_var, t_res));
                self.emit_line(&format!("if ({}.isNil()) break;", t_var));
                self.scopes.push(HashMap::new());
                for (i, vn) in vars.iter().enumerate() {
                    let lv = self.declare_local(vn);
                    self.emit_line(&format!(
                        "auto {} = std::make_shared<ApVal>({}.at({}));",
                        lv, t_res, i
                    ));
                }
                for s in body {
                    self.emit_stmt(s);
                }
                self.scopes.pop();
                self.indent -= 1;
                self.emit_line("}");
                self.indent -= 1;
                self.emit_line("}");
            }
            Stmt::FuncDecl {
                is_local,
                path,
                method,
                params,
                vararg,
                body,
            } => {
                let mut eff_params = params.clone();
                if method.is_some() {
                    eff_params.insert(0, "self".to_string());
                }
                if *is_local && path.len() == 1 && method.is_none() {
                    // 先声明变量以支持递归调用
                    let v = self.declare_local(&path[0]);
                    self.emit_line(&format!("auto {} = std::make_shared<ApVal>(ApVal::nil());", v));
                    let fn_expr = self.emit_lambda(&eff_params, *vararg, body);
                    self.emit_line(&format!("*{} = {};", v, fn_expr));
                } else {
                    let fn_expr = self.emit_lambda(&eff_params, *vararg, body);
                    if path.len() == 1 && method.is_none() {
                        let gs = self.emit_str_cpp(&path[0]);
                        self.emit_line(&format!("setG({}, {});", gs, fn_expr));
                    } else {
                        let mut target = Expr::Ident(path[0].clone());
                        for seg in &path[1..] {
                            target = Expr::Field {
                                base: Box::new(target),
                                name: seg.clone(),
                            };
                        }
                        if let Some(m) = method {
                            target = Expr::Field {
                                base: Box::new(target),
                                name: m.clone(),
                            };
                        }
                        self.emit_assign_target(&target, &fn_expr);
                    }
                }
            }
            Stmt::Return(exprs) => {
                if exprs.is_empty() {
                    self.emit_line("return ApMulti();");
                } else if exprs.len() == 1 {
                    let m = self.emit_expr_multi(&exprs[0]);
                    self.emit_line(&format!("return {};", m));
                } else {
                    let mut parts = Vec::with_capacity(exprs.len());
                    for e in exprs {
                        parts.push(self.emit_expr_val(e));
                    }
                    self.emit_line(&format!("return ApMulti({{{}}});", parts.join(", ")));
                }
            }
            Stmt::Break => {
                self.emit_line("break;");
            }
        }
    }

    fn emit_assign_target(&mut self, target: &Expr, rhs: &str) {
        match target {
            Expr::Ident(name) => {
                if let Some(lv) = self.lookup_local(name) {
                    self.emit_line(&format!("*{} = {};", lv, rhs));
                } else {
                    let gs = self.emit_str_cpp(name);
                    self.emit_line(&format!("setG({}, {});", gs, rhs));
                }
            }
            Expr::Field { base, name } => {
                let b = self.emit_expr_val(base);
                let ks = self.emit_str_cpp(name);
                self.emit_line(&format!("({}).set(ApVal::str({}), {});", b, ks, rhs));
            }
            Expr::Index { base, key } => {
                let b = self.emit_expr_val(base);
                let k = self.emit_expr_val(key);
                self.emit_line(&format!("({}).set({}, {});", b, k, rhs));
            }
            _ => {}
        }
    }

    fn emit_lambda(&mut self, params: &[String], vararg: bool, body: &[Stmt]) -> String {
        let saved_body = std::mem::take(&mut self.body);
        let saved_indent = self.indent;
        self.indent = 1;
        self.scopes.push(HashMap::new());

        let arg_vec = self.fresh_tmp();
        for (i, p) in params.iter().enumerate() {
            let lv = self.declare_local(p);
            self.emit_line(&format!(
                "auto {} = std::make_shared<ApVal>({}.size() > {} ? {}[{}] : ApVal::nil());",
                lv, arg_vec, i, arg_vec, i
            ));
        }
        if vararg {
            let va_var = self.declare_local("__vararg__");
            self.emit_line(&format!("std::vector<ApVal> {};", va_var));
            self.emit_line(&format!(
                "if ({}.size() > {}) {}.assign({}.begin() + {}, {}.end());",
                arg_vec,
                params.len(),
                va_var,
                arg_vec,
                params.len(),
                arg_vec
            ));
        }
        self.emit_flattened_stmts(body);
        self.emit_line("return ApMulti();");
        self.scopes.pop();

        let fn_body = std::mem::replace(&mut self.body, saved_body);
        self.indent = saved_indent;
        format!(
            "ApVal::func([=](const std::vector<ApVal>& {}) -> ApMulti {{\n{}}})",
            arg_vec, fn_body
        )
    }

    fn emit_arg_list(&mut self, args: &[Expr]) -> String {
        if args.is_empty() {
            return "std::vector<ApVal>{}".to_string();
        }
        // 处理尾部为 ... 的透传
        if matches!(args.last(), Some(Expr::VarArg)) {
            if let Some(va) = self.lookup_local("__vararg__") {
                let mut init = Vec::new();
                for a in &args[..args.len() - 1] {
                    init.push(self.emit_expr_val(a));
                }
                return format!(
                    "([&]() {{ std::vector<ApVal> _a = {{{}}}; _a.insert(_a.end(), {}.begin(), {}.end()); return _a; }}())",
                    init.join(", "),
                    va,
                    va
                );
            }
        }
        let mut parts = Vec::with_capacity(args.len());
        for a in args {
            parts.push(self.emit_expr_val(a));
        }
        format!("std::vector<ApVal>{{{}}}", parts.join(", "))
    }

    fn emit_expr_multi(&mut self, expr: &Expr) -> String {
        match expr {
            Expr::Call { callee, args } => {
                // 识别平台原生模块直调（如 motion.Tap / images.FindColor / ui.load / utils.Toast）
                if let Expr::Field { base, name } = callee.as_ref() {
                    if let Expr::Ident(mod_name) = base.as_ref() {
                        if self.lookup_local(mod_name).is_none()
                            && PLATFORM_MODULES.contains(&mod_name.as_str())
                        {
                            let sig = format!("{}.{}", mod_name, name);
                            let (sym, len, key) = self.emit_enc_blob(&sig);
                            let al = self.emit_arg_list(args);
                            return format!(
                                "invokeApiEnc({}, {}u, 0x{:08x}u, {})",
                                sym, len, key, al
                            );
                        }
                    }
                }
                let c = self.emit_expr_val(callee);
                let al = self.emit_arg_list(args);
                format!("({}).call({})", c, al)
            }
            Expr::MethodCall { base, method, args } => {
                let b = self.emit_expr_val(base);
                let (sym, len, key) = self.emit_enc_blob(method);
                let al = self.emit_arg_list(args);
                format!(
                    "mcallEnc({}, {}, {}u, 0x{:08x}u, {})",
                    b, sym, len, key, al
                )
            }
            Expr::VarArg => {
                if let Some(va) = self.lookup_local("__vararg__") {
                    format!("ApMulti({})", va)
                } else {
                    "ApMulti()".to_string()
                }
            }
            other => format!("ApMulti({})", self.emit_expr_val(other)),
        }
    }

    fn emit_expr_val(&mut self, expr: &Expr) -> String {
        match expr {
            Expr::Nil => "ApVal::nil()".to_string(),
            Expr::Bool(b) => format!("ApVal::boolean({})", if *b { "true" } else { "false" }),
            Expr::Num(v) => {
                if v.is_finite() && v.fract() == 0.0 && v.abs() < 9e15 {
                    let iv = *v as i64;
                    if self.flatten_cfg && iv.abs() > 16 {
                        let m_lo = self.next_u32() as u64;
                        let m_hi = self.next_u32() as u64;
                        let mask = (m_hi << 32) | m_lo;
                        let enc = (iv as u64) ^ mask;
                        format!("ApVal::num(obfI64(0x{:016x}ULL, 0x{:016x}ULL))", enc, mask)
                    } else {
                        format!("ApVal::num((int64_t){:.0}LL)", v)
                    }
                } else {
                    format!("ApVal::num({:?})", v)
                }
            }
            Expr::Str(s) => {
                let sc = self.emit_str_cpp(s);
                format!("ApVal::str({})", sc)
            }
            Expr::VarArg => {
                if let Some(va) = self.lookup_local("__vararg__") {
                    format!("({}.empty() ? ApVal::nil() : {}[0])", va, va)
                } else {
                    "ApVal::nil()".to_string()
                }
            }
            Expr::Ident(name) => {
                if let Some(lv) = self.lookup_local(name) {
                    format!("(*{})", lv)
                } else {
                    let gs = self.emit_str_cpp(name);
                    format!("getG({})", gs)
                }
            }
            Expr::Table(fields) => {
                if fields.is_empty() {
                    return "makeTable()".to_string();
                }
                let mut code = String::from("([&]() { auto _t = makeTable(); ");
                let mut arr_idx = 1i64;
                for f in fields {
                    match f {
                        TableField::Array(e) => {
                            let ev = self.emit_expr_val(e);
                            code.push_str(&format!(
                                "_t.set(ApVal::num((int64_t){}LL), {}); ",
                                arr_idx, ev
                            ));
                            arr_idx += 1;
                        }
                        TableField::KeyVal(k, v) => {
                            let kv = self.emit_expr_val(k);
                            let vv = self.emit_expr_val(v);
                            code.push_str(&format!("_t.set({}, {}); ", kv, vv));
                        }
                    }
                }
                code.push_str("return _t; }())");
                code
            }
            Expr::Func {
                params,
                vararg,
                body,
            } => self.emit_lambda(params, *vararg, body),
            Expr::Unary { op, expr } => {
                let e = self.emit_expr_val(expr);
                match op {
                    UnOp::Neg => format!("opNeg({})", e),
                    UnOp::Not => format!("opNot({})", e),
                    UnOp::Len => format!("opLen({})", e),
                }
            }
            Expr::Binary { op, left, right } => {
                let l = self.emit_expr_val(left);
                let r = self.emit_expr_val(right);
                match op {
                    BinOp::And => format!(
                        "([&]() {{ ApVal _l = {}; return _l.truthy() ? ({}) : _l; }}())",
                        l, r
                    ),
                    BinOp::Or => format!(
                        "([&]() {{ ApVal _l = {}; return _l.truthy() ? _l : ({}); }}())",
                        l, r
                    ),
                    BinOp::Add => format!("opAdd({}, {})", l, r),
                    BinOp::Sub => format!("opSub({}, {})", l, r),
                    BinOp::Mul => format!("opMul({}, {})", l, r),
                    BinOp::Div => format!("opDiv({}, {})", l, r),
                    BinOp::Mod => format!("opMod({}, {})", l, r),
                    BinOp::Pow => format!("opPow({}, {})", l, r),
                    BinOp::Cat => format!("opCat({}, {})", l, r),
                    BinOp::Eq => format!("opEq({}, {})", l, r),
                    BinOp::Ne => format!("opNe({}, {})", l, r),
                    BinOp::Lt => format!("opLt({}, {})", l, r),
                    BinOp::Le => format!("opLe({}, {})", l, r),
                    BinOp::Gt => format!("opGt({}, {})", l, r),
                    BinOp::Ge => format!("opGe({}, {})", l, r),
                }
            }
            Expr::Field { base, name } => {
                let b = self.emit_expr_val(base);
                let ks = self.emit_str_cpp(name);
                format!("({}).get(ApVal::str({}))", b, ks)
            }
            Expr::Index { base, key } => {
                let b = self.emit_expr_val(base);
                let k = self.emit_expr_val(key);
                format!("({}).get({})", b, k)
            }
            Expr::Call { .. } | Expr::MethodCall { .. } => {
                format!("({}).first()", self.emit_expr_multi(expr))
            }
        }
    }
}

// ==================== 5. 项目多文件 Lua -> 单文件加密 C++20 源码入口 ====================

pub struct AotCompileOptions {
    pub abi: String,
    pub obfuscate_symbols: bool,
    pub encrypt_strings: bool,
    pub flatten_cfg: bool,
}

pub(crate) fn parse_lua_file(path: &Path) -> Result<Vec<Stmt>, String> {
    let src = fs::read_to_string(path)
        .map_err(|e| format!("读取 Lua 源码失败 ({}): {}", path.display(), e))?;
    let mut lex = Lexer::new(&src);
    let tokens = lex
        .tokenize()
        .map_err(|e| format!("{} 词法错误: {}", path.display(), e))?;
    let mut parser = Parser::new(tokens);
    parser
        .parse_block()
        .map_err(|e| format!("{} 语法错误: {}", path.display(), e))
}

pub(crate) fn collect_lua_modules(dir: &Path, prefix: &str, out: &mut BTreeMap<String, PathBuf>) {
    let Ok(rd) = fs::read_dir(dir) else {
        return;
    };
    for ent in rd.flatten() {
        let p = ent.path();
        let name = ent.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            continue;
        }
        if p.is_dir() {
            let sub = if prefix.is_empty() {
                name
            } else {
                format!("{}.{}", prefix, name)
            };
            collect_lua_modules(&p, &sub, out);
        } else if p
            .extension()
            .and_then(|s| s.to_str())
            .map(|e| e.eq_ignore_ascii_case("lua"))
            .unwrap_or(false)
        {
            let stem = p
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_string();
            let mod_name = if prefix.is_empty() {
                stem
            } else if stem == "init" {
                prefix.to_string()
            } else {
                format!("{}.{}", prefix, stem)
            };
            out.entry(mod_name).or_insert(p);
        }
    }
}

/// 将入口脚本及同项目所有辅助 Lua 模块编译为单个零虚拟机加密 C++20 源码
pub fn transpile_lua_project_to_cpp(
    entry_lua: &Path,
    extra_search_dirs: &[PathBuf],
    opts: &AotCompileOptions,
) -> Result<(String, usize), String> {
    let entry_canon = fs::canonicalize(entry_lua).unwrap_or_else(|_| entry_lua.to_path_buf());
    let mut modules: BTreeMap<String, PathBuf> = BTreeMap::new();
    for dir in extra_search_dirs {
        collect_lua_modules(dir, "", &mut modules);
    }

    // 过滤掉入口文件自身（其余均注册进 embeddedModules 供 require() 静态调用）
    let mut sub_modules: Vec<(String, PathBuf)> = Vec::new();
    let mut seen_paths: HashSet<PathBuf> = HashSet::new();
    seen_paths.insert(entry_canon.clone());
    for (mod_name, p) in modules {
        let canon = fs::canonicalize(&p).unwrap_or_else(|_| p.clone());
        if seen_paths.insert(canon) {
            sub_modules.push((mod_name, p));
        }
    }

    let entry_ast = parse_lua_file(entry_lua)?;
    let mut parsed_subs = Vec::with_capacity(sub_modules.len());
    for (mname, mpath) in &sub_modules {
        parsed_subs.push((mname.clone(), parse_lua_file(mpath)?));
    }

    // 开启混淆保护时，升级为多态自定义虚拟机 VMP（每次构建随机 ISA + 滚动流加密 + 静默反调试密钥派生）
    if opts.flatten_cfg {
        let cpp = crate::core::lua_vmp::compile_project_to_vmp_cpp(
            &entry_ast,
            &parsed_subs,
            &opts.abi,
        )?;
        return Ok((cpp, parsed_subs.len() + 1));
    }

    let seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0xCAFE_BABEu64)
        ^ (std::process::id() as u64).wrapping_mul(0x517C_C1B7_2722_0A95);

    let mut cg = Codegen::new(
        seed,
        opts.obfuscate_symbols,
        opts.encrypt_strings,
        opts.flatten_cfg,
    );

    // 1. 生成每个子模块函数
    let mut mod_fn_decls = String::new();
    let mut mod_reg_lines = String::new();
    for (idx, (mname, mast)) in parsed_subs.iter().enumerate() {
        cg.body.clear();
        cg.indent = 1;
        cg.scopes = vec![HashMap::new()];
        cg.emit_flattened_stmts(mast);
        cg.emit_line("return ApMulti();");
        let fn_name = format!("ap_mod_{}", idx);
        mod_fn_decls.push_str(&format!(
            "static ApMulti {}() {{\n{}}}\n\n",
            fn_name, cg.body
        ));
        let enc_name = cg.emit_str_cpp(mname);
        mod_reg_lines.push_str(&format!(
            "        env().embeddedModules[{}] = &{};\n",
            enc_name, fn_name
        ));
    }

    // 2. 生成入口主逻辑
    cg.body.clear();
    cg.indent = 1;
    cg.scopes = vec![HashMap::new()];
    cg.emit_flattened_stmts(&entry_ast);
    let main_fn_body = cg.body.clone();

    let mut cpp = String::with_capacity(cg.str_decls.len() + mod_fn_decls.len() + main_fn_body.len() + 1024);
    cpp.push_str(&format!("#define AUTOPLAY_TARGET_ABI \"{}\"\n", opts.abi));
    cpp.push_str("#include \"ap_aot_runtime.hpp\"\n\n");
    cpp.push_str("using namespace ap_aot;\n\n");
    cpp.push_str("namespace {\n\n");
    cpp.push_str(&cg.str_decls);
    cpp.push('\n');
    cpp.push_str(&mod_fn_decls);
    cpp.push_str("static ApMulti ap_entry_chunk() {\n");
    cpp.push_str(&main_fn_body);
    cpp.push_str("    return ApMulti();\n");
    cpp.push_str("}\n\n");
    cpp.push_str("} // namespace\n\n");
    cpp.push_str("int main(int argc, char** argv) {\n");
    cpp.push_str("    return runAotMain(argc, argv, []() {\n");
    cpp.push_str(&mod_reg_lines);
    cpp.push_str("        (void)ap_entry_chunk();\n");
    cpp.push_str("    });\n");
    cpp.push_str("}\n");

    Ok((cpp, parsed_subs.len() + 1))
}
