//! AutoPlay 多态自定义虚拟机编译器 (Polymorphic VMP)
//!
//! 专克 Python + Capstone + pyelftools + AI 静态逆向：
//! 1. 每次点击打包随机生成一套全新 256 空间操作码映射 + 非连续 16 位乱序分发键 + 干扰死操作码；
//! 2. 业务 Lua 逻辑全部编译为自定义私有指令流，彻底脱离 x86_64/ARM64 原生指令（Capstone 不可反汇编业务逻辑）；
//! 3. 字节码采用基本块锚点 + 状态滚动流加密（块内每字节解密依赖上一字节明文与 PC，静态线性扫描无法解密）；
//! 4. 字符串常量池与浮点/整数常量池全量使用运行时派生主密钥加密（ELF `.rodata` 无任何业务明文与魔法常量）；
//! 5. 主密钥不以字面量存在，运行时经 4 路 MBA 算术重组 + 静默反调试/反 Frida 校验（检测到调试器不直接 exit，而是静默扰乱密钥）。

use crate::core::lua_aot::{BinOp, Expr, Stmt, TableField, UnOp};
use std::collections::{HashMap, HashSet};

// ==================== 1. 每构建确定性随机引擎 & 混淆常量 ====================

#[derive(Clone)]
struct Rng64 {
    state: u64,
}

impl Rng64 {
    fn new(seed: u64) -> Self {
        Self {
            state: seed ^ 0x9E37_79B9_7F4A_7C15,
        }
    }

    fn next_u64(&mut self) -> u64 {
        let mut z = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        self.state = z;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn next_u32(&mut self) -> u32 {
        (self.next_u64() >> 16) as u32
    }

    fn rand_ident(&mut self, prefix: &str) -> String {
        let v = self.next_u64() & 0xFFFF_FFFF;
        format!("{}_{:08x}", prefix, v)
    }
}

#[inline]
fn mix64(mut x: u64) -> u64 {
    x ^= x >> 30;
    x = x.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x ^= x >> 27;
    x = x.wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

// ==================== 2. 自定义虚拟机指令集定义（每次构建全随机映射到 0..255） ====================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
enum Op {
    Sync = 0,
    Nil,
    True,
    False,
    NumK,
    StrK,
    VarArgM,
    GetLocal,
    SetLocal,
    NewLocal,
    GetUpval,
    SetUpval,
    GetGlobal,
    SetGlobal,
    NewTable,
    GetTable,
    SetTable,
    GetField,
    SetField,
    TblSetList,
    TblSetListMulti,
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Pow,
    Concat,
    Eq,
    Neq,
    Lt,
    Le,
    Gt,
    Ge,
    Neg,
    Not,
    Len,
    Jmp,
    JmpFalse,
    JmpTrue,
    JmpNil,
    JmpFalseKeep,
    JmpTrueKeep,
    ForPrep,
    ForStep,
    Closure,
    Call,
    CallVarArg,
    MethodCall,
    MethodCallVarArg,
    GetMulti,
    Return,
    ReturnVarArg,
    Pop,
    Dup,
}

const ALL_OPS: &[Op] = &[
    Op::Sync,
    Op::Nil,
    Op::True,
    Op::False,
    Op::NumK,
    Op::StrK,
    Op::VarArgM,
    Op::GetLocal,
    Op::SetLocal,
    Op::NewLocal,
    Op::GetUpval,
    Op::SetUpval,
    Op::GetGlobal,
    Op::SetGlobal,
    Op::NewTable,
    Op::GetTable,
    Op::SetTable,
    Op::GetField,
    Op::SetField,
    Op::TblSetList,
    Op::TblSetListMulti,
    Op::Add,
    Op::Sub,
    Op::Mul,
    Op::Div,
    Op::Mod,
    Op::Pow,
    Op::Concat,
    Op::Eq,
    Op::Neq,
    Op::Lt,
    Op::Le,
    Op::Gt,
    Op::Ge,
    Op::Neg,
    Op::Not,
    Op::Len,
    Op::Jmp,
    Op::JmpFalse,
    Op::JmpTrue,
    Op::JmpNil,
    Op::JmpFalseKeep,
    Op::JmpTrueKeep,
    Op::ForPrep,
    Op::ForStep,
    Op::Closure,
    Op::Call,
    Op::CallVarArg,
    Op::MethodCall,
    Op::MethodCallVarArg,
    Op::GetMulti,
    Op::Return,
    Op::ReturnVarArg,
    Op::Pop,
    Op::Dup,
];

struct BuildIsa {
    op_to_byte: [u8; 64],
    decoy_bytes: Vec<u8>,
    dispatch_mul: u32,
    dispatch_add: u32,
    master_key: u64,
    roll_c1: u64,
    roll_c2: u64,
    anchor_c1: u64,
    anchor_c2: u64,
}

impl BuildIsa {
    fn generate(rng: &mut Rng64) -> Self {
        let mut pool: Vec<u8> = (0u8..=255u8).collect();
        // Fisher-Yates 洗牌，每次构建 256 空间彻底重排
        for i in (1..pool.len()).rev() {
            let j = (rng.next_u64() as usize) % (i + 1);
            pool.swap(i, j);
        }
        let mut op_to_byte = [0u8; 64];
        for (i, &op) in ALL_OPS.iter().enumerate() {
            op_to_byte[op as usize] = pool[i];
        }
        let decoy_bytes = pool[ALL_OPS.len()..ALL_OPS.len() + 10].to_vec();
        let dispatch_mul = (rng.next_u32() | 1) & 0x1FFF | 0x0101;
        let dispatch_add = rng.next_u32() & 0xFFFF;
        let master_key = rng.next_u64() | 0x0101_0101_0101_0101;
        let roll_c1 = rng.next_u64() | 1;
        let roll_c2 = rng.next_u64() | 1;
        let anchor_c1 = rng.next_u64() | 1;
        let anchor_c2 = rng.next_u64() | 1;
        Self {
            op_to_byte,
            decoy_bytes,
            dispatch_mul,
            dispatch_add,
            master_key,
            roll_c1,
            roll_c2,
            anchor_c1,
            anchor_c2,
        }
    }

    #[inline]
    fn code_of(&self, op: Op) -> u8 {
        self.op_to_byte[op as usize]
    }

    #[inline]
    fn dispatch_key(&self, op_byte: u8) -> u16 {
        ((op_byte as u32)
            .wrapping_mul(self.dispatch_mul)
            .wrapping_add(self.dispatch_add)
            & 0xFFFF) as u16
    }

    #[inline]
    fn anchor_state(&self, func_salt: u64, pc: usize) -> u64 {
        let pc_mix = (pc as u64)
            .wrapping_mul(self.anchor_c1)
            .wrapping_add(self.anchor_c2);
        mix64(self.master_key ^ func_salt ^ pc_mix)
    }

    #[inline]
    fn step_state(&self, s: u64, plain_byte: u8, next_pc: usize) -> u64 {
        mix64(
            s ^ (plain_byte as u64).wrapping_mul(self.roll_c1)
                ^ (next_pc as u64).wrapping_mul(self.roll_c2),
        )
    }
}

// ==================== 3. 函数原型 & 词法作用域/上值解析 ====================

#[derive(Debug, Clone, Copy)]
enum VarLoc {
    Local(u16),
    Upvalue(u16),
    Global,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct UpvalDesc {
    is_local: bool,
    idx: u16,
}

struct Proto {
    func_salt: u64,
    num_params: u16,
    is_vararg: bool,
    max_locals: u16,
    upvals: Vec<UpvalDesc>,
    raw_code: Vec<u8>,
    sync_pcs: HashSet<usize>,
    enc_code: Vec<u8>,
}

struct ScopeFrame {
    locals: HashMap<String, u16>,
}

struct FnState {
    scopes: Vec<ScopeFrame>,
    next_local: u16,
    upvals: Vec<UpvalDesc>,
    upval_names: HashMap<String, u16>,
    code: Vec<u8>,
    sync_pcs: HashSet<usize>,
    loop_breaks: Vec<Vec<usize>>,
}

impl FnState {
    fn new() -> Self {
        Self {
            scopes: vec![ScopeFrame {
                locals: HashMap::new(),
            }],
            next_local: 0,
            upvals: Vec::new(),
            upval_names: HashMap::new(),
            code: Vec::new(),
            sync_pcs: HashSet::new(),
            loop_breaks: Vec::new(),
        }
    }

    fn alloc_slot(&mut self) -> u16 {
        let s = self.next_local;
        self.next_local += 1;
        s
    }

    fn declare_local(&mut self, name: &str) -> u16 {
        let s = self.alloc_slot();
        if let Some(sc) = self.scopes.last_mut() {
            sc.locals.insert(name.to_string(), s);
        }
        s
    }

    fn lookup_local(&self, name: &str) -> Option<u16> {
        for sc in self.scopes.iter().rev() {
            if let Some(&slot) = sc.locals.get(name) {
                return Some(slot);
            }
        }
        None
    }

    fn add_upval(&mut self, name: &str, is_local: bool, idx: u16) -> u16 {
        if let Some(&u) = self.upval_names.get(name) {
            return u;
        }
        let u = self.upvals.len() as u16;
        self.upvals.push(UpvalDesc { is_local, idx });
        self.upval_names.insert(name.to_string(), u);
        u
    }
}

struct VmpCompiler<'a> {
    isa: &'a BuildIsa,
    rng: &'a mut Rng64,
    str_pool: Vec<String>,
    str_map: HashMap<String, u16>,
    num_pool: Vec<f64>,
    num_map: HashMap<u64, u16>,
    protos: Vec<Proto>,
    fn_stack: Vec<FnState>,
}

impl<'a> VmpCompiler<'a> {
    fn new(isa: &'a BuildIsa, rng: &'a mut Rng64) -> Self {
        Self {
            isa,
            rng,
            str_pool: Vec::new(),
            str_map: HashMap::new(),
            num_pool: Vec::new(),
            num_map: HashMap::new(),
            protos: Vec::new(),
            fn_stack: Vec::new(),
        }
    }

    fn intern_str(&mut self, s: &str) -> u16 {
        if let Some(&id) = self.str_map.get(s) {
            return id;
        }
        let id = self.str_pool.len() as u16;
        self.str_pool.push(s.to_string());
        self.str_map.insert(s.to_string(), id);
        id
    }

    fn intern_num(&mut self, v: f64) -> u16 {
        let bits = v.to_bits();
        if let Some(&id) = self.num_map.get(&bits) {
            return id;
        }
        let id = self.num_pool.len() as u16;
        self.num_pool.push(v);
        self.num_map.insert(bits, id);
        id
    }

    fn cur(&mut self) -> &mut FnState {
        self.fn_stack.last_mut().expect("empty fn_stack")
    }

    fn pc(&self) -> usize {
        self.fn_stack.last().expect("empty fn_stack").code.len()
    }

    fn emit_op(&mut self, op: Op) {
        let b = self.isa.code_of(op);
        self.cur().code.push(b);
    }

    fn emit_u8(&mut self, v: u8) {
        self.cur().code.push(v);
    }

    fn emit_u16(&mut self, v: u16) {
        self.cur().code.extend_from_slice(&v.to_le_bytes());
    }

    fn emit_u32(&mut self, v: u32) {
        self.cur().code.extend_from_slice(&v.to_le_bytes());
    }

    /// 在跳转目标前发射 OP_SYNC 锚点，返回跳转目标 PC（精确位于 OP_SYNC 之后）
    fn emit_label(&mut self) -> usize {
        self.emit_op(Op::Sync);
        let target_pc = self.pc();
        self.cur().sync_pcs.insert(target_pc);
        target_pc
    }

    fn emit_jmp_placeholder(&mut self, op: Op) -> usize {
        self.emit_op(op);
        let patch_at = self.pc();
        self.emit_u32(0);
        patch_at
    }

    fn patch_jmp(&mut self, patch_at: usize, target_pc: usize) {
        let bytes = (target_pc as u32).to_le_bytes();
        let code = &mut self.cur().code;
        code[patch_at..patch_at + 4].copy_from_slice(&bytes);
    }

    /// 递归解析跨多层闭包的词法变量
    fn resolve_var_in(&mut self, depth: usize, name: &str) -> VarLoc {
        if let Some(slot) = self.fn_stack[depth].lookup_local(name) {
            return VarLoc::Local(slot);
        }
        if depth == 0 {
            return VarLoc::Global;
        }
        match self.resolve_var_in(depth - 1, name) {
            VarLoc::Local(parent_slot) => {
                let u = self.fn_stack[depth].add_upval(name, true, parent_slot);
                VarLoc::Upvalue(u)
            }
            VarLoc::Upvalue(parent_u) => {
                let u = self.fn_stack[depth].add_upval(name, false, parent_u);
                VarLoc::Upvalue(u)
            }
            VarLoc::Global => VarLoc::Global,
        }
    }

    fn resolve_var(&mut self, name: &str) -> VarLoc {
        let depth = self.fn_stack.len() - 1;
        self.resolve_var_in(depth, name)
    }

    fn is_multi_expr(e: &Expr) -> bool {
        matches!(e, Expr::Call { .. } | Expr::MethodCall { .. } | Expr::VarArg)
    }

    fn compile_function(
        &mut self,
        params: &[String],
        vararg: bool,
        body: &[Stmt],
    ) -> Result<u16, String> {
        let proto_idx = self.protos.len() as u16;
        let func_salt = self.rng.next_u64() | 1;
        // 占位以保持嵌套函数 proto_idx 稳定
        self.protos.push(Proto {
            func_salt,
            num_params: params.len() as u16,
            is_vararg: vararg,
            max_locals: 0,
            upvals: Vec::new(),
            raw_code: Vec::new(),
            sync_pcs: HashSet::new(),
            enc_code: Vec::new(),
        });

        self.fn_stack.push(FnState::new());
        for p in params {
            self.cur().declare_local(p);
        }
        self.compile_stmts(body)?;
        // 保底返回
        self.emit_op(Op::Return);
        self.emit_u16(0);

        let st = self.fn_stack.pop().unwrap();
        let enc_code = encrypt_proto_code(self.isa, func_salt, &st.code, &st.sync_pcs);
        let p = &mut self.protos[proto_idx as usize];
        p.max_locals = st.next_local;
        p.upvals = st.upvals;
        p.raw_code = st.code;
        p.sync_pcs = st.sync_pcs;
        p.enc_code = enc_code;

        Ok(proto_idx)
    }

    fn compile_block(&mut self, stmts: &[Stmt]) -> Result<(), String> {
        self.cur().scopes.push(ScopeFrame {
            locals: HashMap::new(),
        });
        self.compile_stmts(stmts)?;
        self.cur().scopes.pop();
        Ok(())
    }

    fn compile_stmts(&mut self, stmts: &[Stmt]) -> Result<(), String> {
        for s in stmts {
            self.compile_stmt(s)?;
        }
        Ok(())
    }

    fn compile_stmt(&mut self, stmt: &Stmt) -> Result<(), String> {
        match stmt {
            Stmt::Local { names, values } => {
                if values.is_empty() {
                    for n in names {
                        self.emit_op(Op::Nil);
                        let slot = self.cur().declare_local(n);
                        self.emit_op(Op::NewLocal);
                        self.emit_u16(slot);
                    }
                } else {
                    let last_is_multi = values.last().map(Self::is_multi_expr).unwrap_or(false);
                    let fixed_cnt = if last_is_multi {
                        values.len() - 1
                    } else {
                        values.len()
                    };
                    for e in &values[..fixed_cnt] {
                        self.compile_expr_val(e)?;
                    }
                    if last_is_multi {
                        self.compile_expr_multi(&values[fixed_cnt])?;
                    }
                    // 声明所有局部变量（注意：右侧已求值完，符合 Lua 作用域语义）
                    let mut slots = Vec::with_capacity(names.len());
                    for n in names {
                        slots.push(self.cur().declare_local(n));
                    }
                    // 先把尾部多返回值赋给 fixed_cnt 之后的变量
                    for i in fixed_cnt..names.len() {
                        if last_is_multi {
                            self.emit_op(Op::GetMulti);
                            self.emit_u16((i - fixed_cnt) as u16);
                        } else {
                            self.emit_op(Op::Nil);
                        }
                        self.emit_op(Op::NewLocal);
                        self.emit_u16(slots[i]);
                    }
                    // 栈上还有 fixed_cnt 个值（按逆序弹出）
                    for i in (0..fixed_cnt).rev() {
                        if i < names.len() {
                            self.emit_op(Op::NewLocal);
                            self.emit_u16(slots[i]);
                        } else {
                            self.emit_op(Op::Pop);
                        }
                    }
                }
            }
            Stmt::Assign { targets, values } => {
                // 先求值所有目标对象与键（若有索引/字段）？为简洁准确：先求值全部右侧值，存入临时槽再按序赋给目标，保证 a,b = b,a 与 t[i],i = 1,2 正确
                let last_is_multi = values.last().map(Self::is_multi_expr).unwrap_or(false);
                let fixed_cnt = if last_is_multi {
                    values.len() - 1
                } else {
                    values.len()
                };
                for e in &values[..fixed_cnt] {
                    self.compile_expr_val(e)?;
                }
                if last_is_multi {
                    self.compile_expr_multi(&values[fixed_cnt])?;
                }
                let mut tmp_slots = Vec::with_capacity(targets.len());
                for _ in 0..targets.len() {
                    tmp_slots.push(self.cur().alloc_slot());
                }
                for i in fixed_cnt..targets.len() {
                    if last_is_multi {
                        self.emit_op(Op::GetMulti);
                        self.emit_u16((i - fixed_cnt) as u16);
                    } else {
                        self.emit_op(Op::Nil);
                    }
                    self.emit_op(Op::NewLocal);
                    self.emit_u16(tmp_slots[i]);
                }
                for i in (0..fixed_cnt).rev() {
                    if i < targets.len() {
                        self.emit_op(Op::NewLocal);
                        self.emit_u16(tmp_slots[i]);
                    } else {
                        self.emit_op(Op::Pop);
                    }
                }
                for (t, &tslot) in targets.iter().zip(tmp_slots.iter()) {
                    self.compile_assign_from_slot(t, tslot)?;
                }
            }
            Stmt::Call(expr) => {
                self.compile_expr_discard(expr)?;
            }
            Stmt::Do(stmts) => {
                self.compile_block(stmts)?;
            }
            Stmt::While { cond, body } => {
                let loop_head = self.emit_label();
                self.compile_expr_val(cond)?;
                let exit_patch = self.emit_jmp_placeholder(Op::JmpFalse);
                self.cur().loop_breaks.push(Vec::new());
                self.compile_block(body)?;
                let back = self.emit_jmp_placeholder(Op::Jmp);
                self.patch_jmp(back, loop_head);
                let exit_pc = self.emit_label();
                self.patch_jmp(exit_patch, exit_pc);
                let breaks = self.cur().loop_breaks.pop().unwrap();
                for bp in breaks {
                    self.patch_jmp(bp, exit_pc);
                }
            }
            Stmt::Repeat { body, cond } => {
                let loop_head = self.emit_label();
                self.cur().loop_breaks.push(Vec::new());
                self.cur().scopes.push(ScopeFrame {
                    locals: HashMap::new(),
                });
                self.compile_stmts(body)?;
                // Lua 规定 until 条件可见 repeat 体内声明的局部变量
                self.compile_expr_val(cond)?;
                self.cur().scopes.pop();
                let back = self.emit_jmp_placeholder(Op::JmpFalse);
                self.patch_jmp(back, loop_head);
                let exit_pc = self.emit_label();
                let breaks = self.cur().loop_breaks.pop().unwrap();
                for bp in breaks {
                    self.patch_jmp(bp, exit_pc);
                }
            }
            Stmt::If {
                branches,
                else_body,
            } => {
                let mut end_patches = Vec::new();
                for (cond, body) in branches {
                    self.compile_expr_val(cond)?;
                    let next_patch = self.emit_jmp_placeholder(Op::JmpFalse);
                    self.compile_block(body)?;
                    end_patches.push(self.emit_jmp_placeholder(Op::Jmp));
                    let next_pc = self.emit_label();
                    self.patch_jmp(next_patch, next_pc);
                }
                if let Some(eb) = else_body {
                    self.compile_block(eb)?;
                }
                let end_pc = self.emit_label();
                for ep in end_patches {
                    self.patch_jmp(ep, end_pc);
                }
            }
            Stmt::ForNum {
                var,
                start,
                stop,
                step,
                body,
            } => {
                self.compile_expr_val(start)?;
                self.compile_expr_val(stop)?;
                if let Some(st) = step {
                    self.compile_expr_val(st)?;
                } else {
                    let k1 = self.intern_num(1.0);
                    self.emit_op(Op::NumK);
                    self.emit_u16(k1);
                }
                let cur_slot = self.cur().alloc_slot();
                let _stop_slot = self.cur().alloc_slot();
                let _step_slot = self.cur().alloc_slot();
                self.cur().scopes.push(ScopeFrame {
                    locals: HashMap::new(),
                });
                let var_slot = self.cur().declare_local(var);

                // ForPrep: 弹出 step, stop, start 写入 cur_slot..+2；超界则跳 exit，否则新建 var_slot 单元
                self.emit_op(Op::ForPrep);
                self.emit_u16(cur_slot);
                self.emit_u16(var_slot);
                let exit_patch = self.pc();
                self.emit_u32(0);

                let body_pc = self.emit_label();
                self.cur().loop_breaks.push(Vec::new());
                self.compile_stmts(body)?;

                // ForStep: cur += step；仍在范围内则新建 var_slot 单元并跳回 body_pc
                self.emit_op(Op::ForStep);
                self.emit_u16(cur_slot);
                self.emit_u16(var_slot);
                self.emit_u32(body_pc as u32);

                let exit_pc = self.emit_label();
                self.patch_jmp(exit_patch, exit_pc);
                let breaks = self.cur().loop_breaks.pop().unwrap();
                for bp in breaks {
                    self.patch_jmp(bp, exit_pc);
                }
                self.cur().scopes.pop();
            }
            Stmt::ForIn { vars, iters, body } => {
                let fn_slot = self.cur().alloc_slot();
                let st_slot = self.cur().alloc_slot();
                let ctrl_slot = self.cur().alloc_slot();
                if iters.len() == 1 && Self::is_multi_expr(&iters[0]) {
                    self.compile_expr_multi(&iters[0])?;
                    for (idx, s) in [fn_slot, st_slot, ctrl_slot].iter().enumerate() {
                        self.emit_op(Op::GetMulti);
                        self.emit_u16(idx as u16);
                        self.emit_op(Op::NewLocal);
                        self.emit_u16(*s);
                    }
                } else {
                    for (idx, s) in [fn_slot, st_slot, ctrl_slot].iter().enumerate() {
                        if let Some(e) = iters.get(idx) {
                            self.compile_expr_val(e)?;
                        } else {
                            self.emit_op(Op::Nil);
                        }
                        self.emit_op(Op::NewLocal);
                        self.emit_u16(*s);
                    }
                }

                let loop_head = self.emit_label();
                self.emit_op(Op::GetLocal);
                self.emit_u16(fn_slot);
                self.emit_op(Op::GetLocal);
                self.emit_u16(st_slot);
                self.emit_op(Op::GetLocal);
                self.emit_u16(ctrl_slot);
                self.emit_op(Op::Call);
                self.emit_u16(2);
                self.emit_u8(1); // want_multi = 1

                self.emit_op(Op::GetMulti);
                self.emit_u16(0);
                self.emit_op(Op::Dup);
                self.emit_op(Op::SetLocal);
                self.emit_u16(ctrl_slot);
                let exit_patch = self.emit_jmp_placeholder(Op::JmpNil);

                self.cur().loop_breaks.push(Vec::new());
                self.cur().scopes.push(ScopeFrame {
                    locals: HashMap::new(),
                });
                for (i, vn) in vars.iter().enumerate() {
                    let vs = self.cur().declare_local(vn);
                    self.emit_op(Op::GetMulti);
                    self.emit_u16(i as u16);
                    self.emit_op(Op::NewLocal);
                    self.emit_u16(vs);
                }
                self.compile_stmts(body)?;
                self.cur().scopes.pop();

                let back = self.emit_jmp_placeholder(Op::Jmp);
                self.patch_jmp(back, loop_head);
                let exit_pc = self.emit_label();
                self.patch_jmp(exit_patch, exit_pc);
                let breaks = self.cur().loop_breaks.pop().unwrap();
                for bp in breaks {
                    self.patch_jmp(bp, exit_pc);
                }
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
                    // 先声明再编译函数体，支持自递归闭包
                    self.emit_op(Op::Nil);
                    let slot = self.cur().declare_local(&path[0]);
                    self.emit_op(Op::NewLocal);
                    self.emit_u16(slot);
                    self.compile_closure_push(&eff_params, *vararg, body)?;
                    self.emit_op(Op::SetLocal);
                    self.emit_u16(slot);
                } else {
                    self.compile_closure_push(&eff_params, *vararg, body)?;
                    let tmp = self.cur().alloc_slot();
                    self.emit_op(Op::NewLocal);
                    self.emit_u16(tmp);
                    if path.len() == 1 && method.is_none() {
                        let k = self.intern_str(&path[0]);
                        self.emit_op(Op::GetLocal);
                        self.emit_u16(tmp);
                        self.emit_op(Op::SetGlobal);
                        self.emit_u16(k);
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
                        self.compile_assign_from_slot(&target, tmp)?;
                    }
                }
            }
            Stmt::Return(exprs) => {
                if exprs.is_empty() {
                    self.emit_op(Op::Return);
                    self.emit_u16(0);
                } else if Self::is_multi_expr(exprs.last().unwrap()) {
                    let fixed = exprs.len() - 1;
                    for e in &exprs[..fixed] {
                        self.compile_expr_val(e)?;
                    }
                    self.compile_expr_multi(&exprs[fixed])?;
                    self.emit_op(Op::ReturnVarArg);
                    self.emit_u16(fixed as u16);
                } else {
                    for e in exprs {
                        self.compile_expr_val(e)?;
                    }
                    self.emit_op(Op::Return);
                    self.emit_u16(exprs.len() as u16);
                }
            }
            Stmt::Break => {
                if self.cur().loop_breaks.is_empty() {
                    return Err("循环外部出现无效 break".to_string());
                }
                let p = self.emit_jmp_placeholder(Op::Jmp);
                self.cur().loop_breaks.last_mut().unwrap().push(p);
            }
        }
        Ok(())
    }

    fn compile_assign_from_slot(&mut self, target: &Expr, val_slot: u16) -> Result<(), String> {
        match target {
            Expr::Ident(name) => match self.resolve_var(name) {
                VarLoc::Local(slot) => {
                    self.emit_op(Op::GetLocal);
                    self.emit_u16(val_slot);
                    self.emit_op(Op::SetLocal);
                    self.emit_u16(slot);
                }
                VarLoc::Upvalue(u) => {
                    self.emit_op(Op::GetLocal);
                    self.emit_u16(val_slot);
                    self.emit_op(Op::SetUpval);
                    self.emit_u16(u);
                }
                VarLoc::Global => {
                    let k = self.intern_str(name);
                    self.emit_op(Op::GetLocal);
                    self.emit_u16(val_slot);
                    self.emit_op(Op::SetGlobal);
                    self.emit_u16(k);
                }
            },
            Expr::Field { base, name } => {
                self.compile_expr_val(base)?;
                self.emit_op(Op::GetLocal);
                self.emit_u16(val_slot);
                let k = self.intern_str(name);
                self.emit_op(Op::SetField);
                self.emit_u16(k);
            }
            Expr::Index { base, key } => {
                self.compile_expr_val(base)?;
                self.compile_expr_val(key)?;
                self.emit_op(Op::GetLocal);
                self.emit_u16(val_slot);
                self.emit_op(Op::SetTable);
            }
            _ => return Err("无效赋值目标".to_string()),
        }
        Ok(())
    }

    fn compile_closure_push(
        &mut self,
        params: &[String],
        vararg: bool,
        body: &[Stmt],
    ) -> Result<(), String> {
        let proto_idx = self.compile_function(params, vararg, body)?;
        let upvals = self.protos[proto_idx as usize].upvals.clone();
        self.emit_op(Op::Closure);
        self.emit_u16(proto_idx);
        self.emit_u8(upvals.len().min(255) as u8);
        for uv in upvals.iter().take(255) {
            self.emit_u8(if uv.is_local { 1 } else { 0 });
            self.emit_u16(uv.idx);
        }
        Ok(())
    }

    /// 求值表达式并保证将结果存入 frame.last_multi（不向栈压值）
    fn compile_expr_multi(&mut self, expr: &Expr) -> Result<(), String> {
        match expr {
            Expr::VarArg => {
                self.emit_op(Op::VarArgM);
                Ok(())
            }
            Expr::Call { callee, args } => self.compile_call(callee, args, 1),
            Expr::MethodCall { base, method, args } => {
                self.compile_method_call(base, method, args, 1)
            }
            _ => {
                self.compile_expr_val(expr)?;
                // 包装单值到 last_multi 极少走到，但为完备性起见：
                self.emit_op(Op::Pop);
                Ok(())
            }
        }
    }

    fn compile_expr_discard(&mut self, expr: &Expr) -> Result<(), String> {
        match expr {
            Expr::Call { callee, args } => self.compile_call(callee, args, 2),
            Expr::MethodCall { base, method, args } => {
                self.compile_method_call(base, method, args, 2)
            }
            _ => {
                self.compile_expr_val(expr)?;
                self.emit_op(Op::Pop);
                Ok(())
            }
        }
    }

    fn compile_call(&mut self, callee: &Expr, args: &[Expr], want_multi: u8) -> Result<(), String> {
        self.compile_expr_val(callee)?;
        let last_multi = args.last().map(Self::is_multi_expr).unwrap_or(false);
        if last_multi {
            let fixed = args.len() - 1;
            for a in &args[..fixed] {
                self.compile_expr_val(a)?;
            }
            self.compile_expr_multi(&args[fixed])?;
            self.emit_op(Op::CallVarArg);
            self.emit_u16(fixed as u16);
            self.emit_u8(want_multi);
        } else {
            for a in args {
                self.compile_expr_val(a)?;
            }
            self.emit_op(Op::Call);
            self.emit_u16(args.len() as u16);
            self.emit_u8(want_multi);
        }
        Ok(())
    }

    fn compile_method_call(
        &mut self,
        base: &Expr,
        method: &str,
        args: &[Expr],
        want_multi: u8,
    ) -> Result<(), String> {
        self.compile_expr_val(base)?;
        let mk = self.intern_str(method);
        let last_multi = args.last().map(Self::is_multi_expr).unwrap_or(false);
        if last_multi {
            let fixed = args.len() - 1;
            for a in &args[..fixed] {
                self.compile_expr_val(a)?;
            }
            self.compile_expr_multi(&args[fixed])?;
            self.emit_op(Op::MethodCallVarArg);
            self.emit_u16(mk);
            self.emit_u16(fixed as u16);
            self.emit_u8(want_multi);
        } else {
            for a in args {
                self.compile_expr_val(a)?;
            }
            self.emit_op(Op::MethodCall);
            self.emit_u16(mk);
            self.emit_u16(args.len() as u16);
            self.emit_u8(want_multi);
        }
        Ok(())
    }

    /// 求值表达式并向操作数栈压入 1 个 ApVal
    fn compile_expr_val(&mut self, expr: &Expr) -> Result<(), String> {
        match expr {
            Expr::Nil => self.emit_op(Op::Nil),
            Expr::Bool(true) => self.emit_op(Op::True),
            Expr::Bool(false) => self.emit_op(Op::False),
            Expr::Num(v) => {
                let k = self.intern_num(*v);
                self.emit_op(Op::NumK);
                self.emit_u16(k);
            }
            Expr::Str(s) => {
                let k = self.intern_str(s);
                self.emit_op(Op::StrK);
                self.emit_u16(k);
            }
            Expr::VarArg => {
                self.emit_op(Op::VarArgM);
                self.emit_op(Op::GetMulti);
                self.emit_u16(0);
            }
            Expr::Ident(name) => match self.resolve_var(name) {
                VarLoc::Local(slot) => {
                    self.emit_op(Op::GetLocal);
                    self.emit_u16(slot);
                }
                VarLoc::Upvalue(u) => {
                    self.emit_op(Op::GetUpval);
                    self.emit_u16(u);
                }
                VarLoc::Global => {
                    let k = self.intern_str(name);
                    self.emit_op(Op::GetGlobal);
                    self.emit_u16(k);
                }
            },
            Expr::Table(fields) => {
                self.emit_op(Op::NewTable);
                let mut arr_idx: u16 = 1;
                let total = fields.len();
                for (fi, f) in fields.iter().enumerate() {
                    match f {
                        TableField::Array(e) => {
                            let is_last = fi + 1 == total;
                            if is_last && Self::is_multi_expr(e) {
                                self.compile_expr_multi(e)?;
                                self.emit_op(Op::TblSetListMulti);
                                self.emit_u16(arr_idx);
                            } else {
                                self.compile_expr_val(e)?;
                                self.emit_op(Op::TblSetList);
                                self.emit_u16(arr_idx);
                                self.emit_u16(1);
                                arr_idx = arr_idx.saturating_add(1);
                            }
                        }
                        TableField::KeyVal(k, v) => {
                            self.emit_op(Op::Dup);
                            self.compile_expr_val(k)?;
                            self.compile_expr_val(v)?;
                            self.emit_op(Op::SetTable);
                        }
                    }
                }
            }
            Expr::Func {
                params,
                vararg,
                body,
            } => {
                self.compile_closure_push(params, *vararg, body)?;
            }
            Expr::Unary { op, expr } => {
                self.compile_expr_val(expr)?;
                match op {
                    UnOp::Neg => self.emit_op(Op::Neg),
                    UnOp::Not => self.emit_op(Op::Not),
                    UnOp::Len => self.emit_op(Op::Len),
                }
            }
            Expr::Binary { op, left, right } => match op {
                BinOp::And => {
                    self.compile_expr_val(left)?;
                    let skip = self.emit_jmp_placeholder(Op::JmpFalseKeep);
                    self.compile_expr_val(right)?;
                    let end_pc = self.emit_label();
                    self.patch_jmp(skip, end_pc);
                }
                BinOp::Or => {
                    self.compile_expr_val(left)?;
                    let skip = self.emit_jmp_placeholder(Op::JmpTrueKeep);
                    self.compile_expr_val(right)?;
                    let end_pc = self.emit_label();
                    self.patch_jmp(skip, end_pc);
                }
                _ => {
                    self.compile_expr_val(left)?;
                    self.compile_expr_val(right)?;
                    let vm_op = match op {
                        BinOp::Add => Op::Add,
                        BinOp::Sub => Op::Sub,
                        BinOp::Mul => Op::Mul,
                        BinOp::Div => Op::Div,
                        BinOp::Mod => Op::Mod,
                        BinOp::Pow => Op::Pow,
                        BinOp::Cat => Op::Concat,
                        BinOp::Eq => Op::Eq,
                        BinOp::Ne => Op::Neq,
                        BinOp::Lt => Op::Lt,
                        BinOp::Le => Op::Le,
                        BinOp::Gt => Op::Gt,
                        BinOp::Ge => Op::Ge,
                        BinOp::And | BinOp::Or => unreachable!(),
                    };
                    self.emit_op(vm_op);
                }
            },
            Expr::Field { base, name } => {
                self.compile_expr_val(base)?;
                let k = self.intern_str(name);
                self.emit_op(Op::GetField);
                self.emit_u16(k);
            }
            Expr::Index { base, key } => {
                self.compile_expr_val(base)?;
                self.compile_expr_val(key)?;
                self.emit_op(Op::GetTable);
            }
            Expr::Call { callee, args } => {
                self.compile_call(callee, args, 0)?;
            }
            Expr::MethodCall { base, method, args } => {
                self.compile_method_call(base, method, args, 0)?;
            }
        }
        Ok(())
    }
}

/// 逐字节基本块锚点 + 状态滚动加密：
/// - 在函数起始 (pc=0) 与每个 OP_SYNC 之后 (sync_pcs)，流状态 S 锚定为 anchor_state(func_salt, pc)；
/// - 块内每个字节 c[pc] = plain ^ (S >> 8)，然后 S = step_state(S, plain, pc + 1)。
fn encrypt_proto_code(
    isa: &BuildIsa,
    func_salt: u64,
    raw: &[u8],
    sync_pcs: &HashSet<usize>,
) -> Vec<u8> {
    let mut enc = Vec::with_capacity(raw.len());
    let mut s = isa.anchor_state(func_salt, 0);
    for (pc, &plain) in raw.iter().enumerate() {
        if pc > 0 && sync_pcs.contains(&pc) {
            s = isa.anchor_state(func_salt, pc);
        }
        let mask = ((s >> 8) & 0xFF) as u8;
        enc.push(plain ^ mask);
        s = isa.step_state(s, plain, pc + 1);
    }
    enc
}

// ==================== 4. 生成多态混淆 C++20 虚拟机源码 ====================

fn fmt_u8_array(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 5 + 4);
    for (i, b) in bytes.iter().enumerate() {
        if i > 0 {
            s.push(',');
            if i % 24 == 0 {
                s.push('\n');
                s.push_str("    ");
            }
        }
        s.push_str(&format!("0x{:02x}", b));
    }
    s
}

/// 生成编译期混淆字符串字面量（用于静默反调试路径如 /proc/self/status、TracerPid:、frida 等，彻底消除 .rodata 明文）
fn emit_inline_obf_str(rng: &mut Rng64, plain: &str) -> String {
    let key = (rng.next_u64() & 0xFF) as u8 | 0x23;
    let step = ((rng.next_u64() >> 8) & 0x3F) as u8 | 0x05;
    let mut enc = Vec::with_capacity(plain.len());
    for (i, b) in plain.as_bytes().iter().enumerate() {
        let k = key.wrapping_add((i as u8).wrapping_mul(step)) ^ ((i as u8).rotate_left(3));
        enc.push(b ^ k);
    }
    format!(
        "([&](){{ static const uint8_t d[]={{{}}}; std::string r({}, '\\0'); uint8_t k=0x{:02x},st=0x{:02x}; for(size_t i=0;i<{};++i){{ uint8_t m=(uint8_t)(k+(uint8_t)(i*st))^((uint8_t)(((i&0xFF)<<3)|((i&0xFF)>>5))); r[i]=(char)(d[i]^m); }} return r; }})()",
        fmt_u8_array(&enc),
        enc.len(),
        key,
        step,
        enc.len()
    )
}

/// 生成单个模块及主入口的完整多态 VMP C++20 源码
pub(crate) fn compile_project_to_vmp_cpp(
    entry_ast: &[Stmt],
    sub_modules: &[(String, Vec<Stmt>)],
    abi: &str,
) -> Result<String, String> {
    let seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0xA5A5_5A5A_1234_5678)
        ^ (std::process::id() as u64).wrapping_mul(0x517C_C1B7_2722_0A95)
        ^ (entry_ast.len() as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);

    let mut rng = Rng64::new(seed);
    let isa = BuildIsa::generate(&mut rng);

    let mut comp = VmpCompiler::new(&isa, &mut rng);

    // 1. 先编译全部子模块原型
    let mut mod_entries: Vec<(u16, u16)> = Vec::with_capacity(sub_modules.len());
    for (mname, mast) in sub_modules {
        let name_k = comp.intern_str(mname);
        let pid = comp.compile_function(&[], false, mast)?;
        mod_entries.push((name_k, pid));
    }

    // 2. 编译主入口原型
    let main_proto_idx = comp.compile_function(&[], false, entry_ast)?;

    // 3. 加密全部字符串常量池与数字常量池（与运行期 master_key 绑定）
    let mut str_blob: Vec<u8> = Vec::new();
    let mut str_meta: Vec<(u32, u32, u64)> = Vec::with_capacity(comp.str_pool.len());
    for (idx, s) in comp.str_pool.iter().enumerate() {
        let salt = comp.rng.next_u64() | 1;
        let off = str_blob.len() as u32;
        let bytes = s.as_bytes();
        let mut ks = mix64(isa.master_key ^ salt ^ (idx as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15));
        for (i, &b) in bytes.iter().enumerate() {
            if i % 8 == 0 && i > 0 {
                ks = mix64(ks ^ (i as u64));
            }
            let kb = ((ks >> ((i % 8) * 8)) & 0xFF) as u8;
            str_blob.push(b ^ kb);
        }
        str_meta.push((off, bytes.len() as u32, salt));
    }

    let mut num_enc: Vec<(u64, u64)> = Vec::with_capacity(comp.num_pool.len());
    for (idx, &v) in comp.num_pool.iter().enumerate() {
        let salt = comp.rng.next_u64() | 1;
        let mask = mix64(isa.master_key ^ salt ^ (idx as u64).wrapping_mul(0xBF58_476D_1CE4_E5B9));
        num_enc.push((v.to_bits() ^ mask, salt));
    }

    // 4. 将全部函数加密字节码拼接进单个大字节数组，消除函数边界特征
    let mut code_blob: Vec<u8> = Vec::new();
    let mut proto_spans: Vec<(u32, u32)> = Vec::with_capacity(comp.protos.len());
    for p in &comp.protos {
        let off = code_blob.len() as u32;
        code_blob.extend_from_slice(&p.enc_code);
        // 函数间填充随机噪声字节（4..16 字节），打乱静态边界分析
        let pad = 4 + (comp.rng.next_u64() as usize % 13);
        for _ in 0..pad {
            code_blob.push((comp.rng.next_u64() & 0xFF) as u8);
        }
        proto_spans.push((off, p.enc_code.len() as u32));
    }

    // 5. 生成 4 路 MBA 拆分主密钥（master_key = (p0 + p1) ^ (p2 + p3) 经 MBA 等式展开）
    let p0 = comp.rng.next_u64();
    let p1 = comp.rng.next_u64();
    let p2 = comp.rng.next_u64();
    let sum01 = p0.wrapping_add(p1);
    let target23 = sum01 ^ isa.master_key;
    let p3 = target23.wrapping_sub(p2);

    // 6. 随机化所有 C++ 内部标识符（彻底消除 ap_entry_chunk / VmExec / Proto 等语义名）
    let id_ns = comp.rng.rand_ident("_n");
    let id_mix = comp.rng.rand_ident("_x");
    let id_keyfn = comp.rng.rand_ident("_k");
    let id_chk = comp.rng.rand_ident("_g");
    let id_proto_st = comp.rng.rand_ident("_p");
    let id_smeta = comp.rng.rand_ident("_s");
    let id_nmeta = comp.rng.rand_ident("_d");
    let id_cblob = comp.rng.rand_ident("_c");
    let id_sblob = comp.rng.rand_ident("_b");
    let id_ptab = comp.rng.rand_ident("_t");
    let id_dec_s = comp.rng.rand_ident("_ds");
    let id_dec_n = comp.rng.rand_ident("_dn");
    let id_exec = comp.rng.rand_ident("_e");
    let id_boot = comp.rng.rand_ident("_r");

    // 7. 构造乱序 switch case 块（55 个真实指令 + 10 个 MBA 干扰死操作码）
    let mut case_blocks: Vec<(u64, String)> = Vec::with_capacity(ALL_OPS.len() + isa.decoy_bytes.len());

    let push_case = |blocks: &mut Vec<(u64, String)>, rng: &mut Rng64, dk: u16, body: String| {
        blocks.push((rng.next_u64(), format!("        case {}u: {{\n{}            break;\n        }}\n", dk, body)));
    };

    // --- 全部真实指令处理器 ---
    push_case(&mut case_blocks, comp.rng, isa.dispatch_key(isa.code_of(Op::Sync)),
        "            _st = _anchor(_pc);\n".to_string());
    push_case(&mut case_blocks, comp.rng, isa.dispatch_key(isa.code_of(Op::Nil)),
        "            _stk.push_back(ApVal::nil());\n".to_string());
    push_case(&mut case_blocks, comp.rng, isa.dispatch_key(isa.code_of(Op::True)),
        "            _stk.push_back(ApVal::boolean(true));\n".to_string());
    push_case(&mut case_blocks, comp.rng, isa.dispatch_key(isa.code_of(Op::False)),
        "            _stk.push_back(ApVal::boolean(false));\n".to_string());
    push_case(&mut case_blocks, comp.rng, isa.dispatch_key(isa.code_of(Op::NumK)),
        format!("            uint16_t ki = _ru16(); _stk.push_back(ApVal::num({}(ki, _mk)));\n", id_dec_n));
    push_case(&mut case_blocks, comp.rng, isa.dispatch_key(isa.code_of(Op::StrK)),
        format!("            uint16_t ki = _ru16(); _stk.push_back(ApVal::str({}(ki, _mk)));\n", id_dec_s));
    push_case(&mut case_blocks, comp.rng, isa.dispatch_key(isa.code_of(Op::VarArgM)),
        "            _lm = ApMulti(_va);\n".to_string());
    push_case(&mut case_blocks, comp.rng, isa.dispatch_key(isa.code_of(Op::GetLocal)),
        "            uint16_t sl = _ru16(); _stk.push_back(sl < _loc.size() && _loc[sl] ? *_loc[sl] : ApVal::nil());\n".to_string());
    push_case(&mut case_blocks, comp.rng, isa.dispatch_key(isa.code_of(Op::SetLocal)),
        "            uint16_t sl = _ru16(); ApVal v = _pop(); if (sl < _loc.size()) { if (!_loc[sl]) _loc[sl] = std::make_shared<ApVal>(std::move(v)); else *_loc[sl] = std::move(v); }\n".to_string());
    push_case(&mut case_blocks, comp.rng, isa.dispatch_key(isa.code_of(Op::NewLocal)),
        "            uint16_t sl = _ru16(); ApVal v = _pop(); if (sl < _loc.size()) _loc[sl] = std::make_shared<ApVal>(std::move(v));\n".to_string());
    push_case(&mut case_blocks, comp.rng, isa.dispatch_key(isa.code_of(Op::GetUpval)),
        "            uint16_t ui = _ru16(); _stk.push_back(ui < _upv.size() && _upv[ui] ? *_upv[ui] : ApVal::nil());\n".to_string());
    push_case(&mut case_blocks, comp.rng, isa.dispatch_key(isa.code_of(Op::SetUpval)),
        "            uint16_t ui = _ru16(); ApVal v = _pop(); if (ui < _upv.size() && _upv[ui]) *_upv[ui] = std::move(v);\n".to_string());
    push_case(&mut case_blocks, comp.rng, isa.dispatch_key(isa.code_of(Op::GetGlobal)),
        format!("            uint16_t ki = _ru16(); _stk.push_back(getG({}(ki, _mk)));\n", id_dec_s));
    push_case(&mut case_blocks, comp.rng, isa.dispatch_key(isa.code_of(Op::SetGlobal)),
        format!("            uint16_t ki = _ru16(); ApVal v = _pop(); setG({}(ki, _mk), v);\n", id_dec_s));
    push_case(&mut case_blocks, comp.rng, isa.dispatch_key(isa.code_of(Op::NewTable)),
        "            _stk.push_back(ApVal::table(std::make_shared<ApTable>()));\n".to_string());
    push_case(&mut case_blocks, comp.rng, isa.dispatch_key(isa.code_of(Op::GetTable)),
        "            ApVal k = _pop(); ApVal t = _pop(); _stk.push_back(t.get(k));\n".to_string());
    push_case(&mut case_blocks, comp.rng, isa.dispatch_key(isa.code_of(Op::SetTable)),
        "            ApVal v = _pop(); ApVal k = _pop(); ApVal t = _pop(); t.set(k, v);\n".to_string());
    push_case(&mut case_blocks, comp.rng, isa.dispatch_key(isa.code_of(Op::GetField)),
        format!("            uint16_t ki = _ru16(); ApVal t = _pop(); _stk.push_back(t.get(ApVal::str({}(ki, _mk))));\n", id_dec_s));
    push_case(&mut case_blocks, comp.rng, isa.dispatch_key(isa.code_of(Op::SetField)),
        format!("            uint16_t ki = _ru16(); ApVal v = _pop(); ApVal t = _pop(); t.set(ApVal::str({}(ki, _mk)), v);\n", id_dec_s));
    push_case(&mut case_blocks, comp.rng, isa.dispatch_key(isa.code_of(Op::TblSetList)),
        "            uint16_t si = _ru16(); uint16_t cnt = _ru16(); size_t base = _stk.size() - cnt; ApVal& tbl = _stk[base - 1]; for (uint16_t i = 0; i < cnt; ++i) tbl.set(ApVal::num(si + i), _stk[base + i]); _stk.resize(base);\n".to_string());
    push_case(&mut case_blocks, comp.rng, isa.dispatch_key(isa.code_of(Op::TblSetListMulti)),
        "            uint16_t si = _ru16(); ApVal& tbl = _stk.back(); for (size_t i = 0; i < _lm.vals.size(); ++i) tbl.set(ApVal::num(double(si) + double(i)), _lm.vals[i]);\n".to_string());
    push_case(&mut case_blocks, comp.rng, isa.dispatch_key(isa.code_of(Op::Add)),
        "            ApVal b = _pop(); ApVal a = _pop(); _stk.push_back(ApVal::num(a.toNum() + b.toNum()));\n".to_string());
    push_case(&mut case_blocks, comp.rng, isa.dispatch_key(isa.code_of(Op::Sub)),
        "            ApVal b = _pop(); ApVal a = _pop(); _stk.push_back(ApVal::num(a.toNum() - b.toNum()));\n".to_string());
    push_case(&mut case_blocks, comp.rng, isa.dispatch_key(isa.code_of(Op::Mul)),
        "            ApVal b = _pop(); ApVal a = _pop(); _stk.push_back(ApVal::num(a.toNum() * b.toNum()));\n".to_string());
    push_case(&mut case_blocks, comp.rng, isa.dispatch_key(isa.code_of(Op::Div)),
        "            ApVal b = _pop(); ApVal a = _pop(); _stk.push_back(ApVal::num(a.toNum() / b.toNum()));\n".to_string());
    push_case(&mut case_blocks, comp.rng, isa.dispatch_key(isa.code_of(Op::Mod)),
        "            ApVal b = _pop(); ApVal a = _pop(); double av = a.toNum(), bv = b.toNum(); _stk.push_back(ApVal::num(av - std::floor(av / bv) * bv));\n".to_string());
    push_case(&mut case_blocks, comp.rng, isa.dispatch_key(isa.code_of(Op::Pow)),
        "            ApVal b = _pop(); ApVal a = _pop(); _stk.push_back(ApVal::num(std::pow(a.toNum(), b.toNum())));\n".to_string());
    push_case(&mut case_blocks, comp.rng, isa.dispatch_key(isa.code_of(Op::Concat)),
        "            ApVal b = _pop(); ApVal a = _pop(); _stk.push_back(ApVal::str(a.toStr() + b.toStr()));\n".to_string());
    push_case(&mut case_blocks, comp.rng, isa.dispatch_key(isa.code_of(Op::Eq)),
        "            ApVal b = _pop(); ApVal a = _pop(); _stk.push_back(ApVal::boolean(a.equals(b)));\n".to_string());
    push_case(&mut case_blocks, comp.rng, isa.dispatch_key(isa.code_of(Op::Neq)),
        "            ApVal b = _pop(); ApVal a = _pop(); _stk.push_back(ApVal::boolean(!a.equals(b)));\n".to_string());
    push_case(&mut case_blocks, comp.rng, isa.dispatch_key(isa.code_of(Op::Lt)),
        "            ApVal b = _pop(); ApVal a = _pop(); bool r = (a.tag == Tag::Str && b.tag == Tag::Str) ? (a.s < b.s) : (a.toNum() < b.toNum()); _stk.push_back(ApVal::boolean(r));\n".to_string());
    push_case(&mut case_blocks, comp.rng, isa.dispatch_key(isa.code_of(Op::Le)),
        "            ApVal b = _pop(); ApVal a = _pop(); bool r = (a.tag == Tag::Str && b.tag == Tag::Str) ? (a.s <= b.s) : (a.toNum() <= b.toNum()); _stk.push_back(ApVal::boolean(r));\n".to_string());
    push_case(&mut case_blocks, comp.rng, isa.dispatch_key(isa.code_of(Op::Gt)),
        "            ApVal b = _pop(); ApVal a = _pop(); bool r = (a.tag == Tag::Str && b.tag == Tag::Str) ? (a.s > b.s) : (a.toNum() > b.toNum()); _stk.push_back(ApVal::boolean(r));\n".to_string());
    push_case(&mut case_blocks, comp.rng, isa.dispatch_key(isa.code_of(Op::Ge)),
        "            ApVal b = _pop(); ApVal a = _pop(); bool r = (a.tag == Tag::Str && b.tag == Tag::Str) ? (a.s >= b.s) : (a.toNum() >= b.toNum()); _stk.push_back(ApVal::boolean(r));\n".to_string());
    push_case(&mut case_blocks, comp.rng, isa.dispatch_key(isa.code_of(Op::Neg)),
        "            ApVal a = _pop(); _stk.push_back(ApVal::num(-a.toNum()));\n".to_string());
    push_case(&mut case_blocks, comp.rng, isa.dispatch_key(isa.code_of(Op::Not)),
        "            ApVal a = _pop(); _stk.push_back(ApVal::boolean(!a.truthy()));\n".to_string());
    push_case(&mut case_blocks, comp.rng, isa.dispatch_key(isa.code_of(Op::Len)),
        "            ApVal a = _pop(); _stk.push_back(ApVal::num(static_cast<int64_t>(a.len())));\n".to_string());
    push_case(&mut case_blocks, comp.rng, isa.dispatch_key(isa.code_of(Op::Jmp)),
        "            uint32_t t = _ru32(); _pc = t; _st = _anchor(_pc);\n".to_string());
    push_case(&mut case_blocks, comp.rng, isa.dispatch_key(isa.code_of(Op::JmpFalse)),
        "            uint32_t t = _ru32(); ApVal c = _pop(); if (!c.truthy()) { _pc = t; _st = _anchor(_pc); }\n".to_string());
    push_case(&mut case_blocks, comp.rng, isa.dispatch_key(isa.code_of(Op::JmpTrue)),
        "            uint32_t t = _ru32(); ApVal c = _pop(); if (c.truthy()) { _pc = t; _st = _anchor(_pc); }\n".to_string());
    push_case(&mut case_blocks, comp.rng, isa.dispatch_key(isa.code_of(Op::JmpNil)),
        "            uint32_t t = _ru32(); ApVal c = _pop(); if (c.isNil()) { _pc = t; _st = _anchor(_pc); }\n".to_string());
    push_case(&mut case_blocks, comp.rng, isa.dispatch_key(isa.code_of(Op::JmpFalseKeep)),
        "            uint32_t t = _ru32(); if (!_stk.back().truthy()) { _pc = t; _st = _anchor(_pc); } else { _stk.pop_back(); }\n".to_string());
    push_case(&mut case_blocks, comp.rng, isa.dispatch_key(isa.code_of(Op::JmpTrueKeep)),
        "            uint32_t t = _ru32(); if (_stk.back().truthy()) { _pc = t; _st = _anchor(_pc); } else { _stk.pop_back(); }\n".to_string());
    push_case(&mut case_blocks, comp.rng, isa.dispatch_key(isa.code_of(Op::ForPrep)),
        "            uint16_t cs = _ru16(); uint16_t vs = _ru16(); uint32_t ex = _ru32();\n            double step = _pop().toNum(); double stop = _pop().toNum(); double cur = _pop().toNum();\n            _loc[cs] = std::make_shared<ApVal>(ApVal::num(cur));\n            _loc[cs + 1] = std::make_shared<ApVal>(ApVal::num(stop));\n            _loc[cs + 2] = std::make_shared<ApVal>(ApVal::num(step));\n            if (step >= 0.0 ? (cur > stop) : (cur < stop)) { _pc = ex; _st = _anchor(_pc); }\n            else { _loc[vs] = std::make_shared<ApVal>(ApVal::num(cur)); }\n".to_string());
    push_case(&mut case_blocks, comp.rng, isa.dispatch_key(isa.code_of(Op::ForStep)),
        "            uint16_t cs = _ru16(); uint16_t vs = _ru16(); uint32_t lp = _ru32();\n            double step = _loc[cs + 2]->toNum(); double stop = _loc[cs + 1]->toNum(); double cur = _loc[cs]->toNum() + step;\n            *_loc[cs] = ApVal::num(cur);\n            if (step >= 0.0 ? (cur <= stop) : (cur >= stop)) { _loc[vs] = std::make_shared<ApVal>(ApVal::num(cur)); _pc = lp; _st = _anchor(_pc); }\n".to_string());
    push_case(&mut case_blocks, comp.rng, isa.dispatch_key(isa.code_of(Op::Closure)),
        format!("            uint16_t pi = _ru16(); uint8_t nu = _ru8();\n            std::vector<std::shared_ptr<ApVal>> cap; cap.reserve(nu);\n            for (uint8_t i = 0; i < nu; ++i) {{\n                uint8_t il = _ru8(); uint16_t ix = _ru16();\n                if (il) cap.push_back(ix < _loc.size() && _loc[ix] ? _loc[ix] : std::make_shared<ApVal>(ApVal::nil()));\n                else cap.push_back(ix < _upv.size() && _upv[ix] ? _upv[ix] : std::make_shared<ApVal>(ApVal::nil()));\n            }}\n            uint64_t mkc = _mk;\n            _stk.push_back(ApVal::func([pi, cap = std::move(cap), mkc](const std::vector<ApVal>& a) -> ApMulti {{ return {}(pi, cap, a, mkc); }}));\n", id_exec));
    push_case(&mut case_blocks, comp.rng, isa.dispatch_key(isa.code_of(Op::Call)),
        "            uint16_t ac = _ru16(); uint8_t wm = _ru8();\n            size_t base = _stk.size() - ac;\n            std::vector<ApVal> av(_stk.begin() + base, _stk.end());\n            _stk.resize(base);\n            ApVal fn = _pop();\n            ApMulti res = fn.call(av);\n            if (wm == 0) _stk.push_back(res.first());\n            else if (wm == 1) _lm = std::move(res);\n".to_string());
    push_case(&mut case_blocks, comp.rng, isa.dispatch_key(isa.code_of(Op::CallVarArg)),
        "            uint16_t fc = _ru16(); uint8_t wm = _ru8();\n            size_t base = _stk.size() - fc;\n            std::vector<ApVal> av(_stk.begin() + base, _stk.end());\n            _stk.resize(base);\n            for (auto& mv : _lm.vals) av.push_back(mv);\n            ApVal fn = _pop();\n            ApMulti res = fn.call(av);\n            if (wm == 0) _stk.push_back(res.first());\n            else if (wm == 1) _lm = std::move(res);\n".to_string());
    push_case(&mut case_blocks, comp.rng, isa.dispatch_key(isa.code_of(Op::MethodCall)),
        format!("            uint16_t mk_i = _ru16(); uint16_t ac = _ru16(); uint8_t wm = _ru8();\n            size_t base = _stk.size() - ac;\n            ApVal self = _stk[base - 1];\n            std::vector<ApVal> av; av.reserve(ac + 1); av.push_back(self);\n            for (size_t i = base; i < _stk.size(); ++i) av.push_back(std::move(_stk[i]));\n            _stk.resize(base - 1);\n            ApVal fn = self.get(ApVal::str({}(mk_i, _mk)));\n            ApMulti res = fn.call(av);\n            if (wm == 0) _stk.push_back(res.first());\n            else if (wm == 1) _lm = std::move(res);\n", id_dec_s));
    push_case(&mut case_blocks, comp.rng, isa.dispatch_key(isa.code_of(Op::MethodCallVarArg)),
        format!("            uint16_t mk_i = _ru16(); uint16_t fc = _ru16(); uint8_t wm = _ru8();\n            size_t base = _stk.size() - fc;\n            ApVal self = _stk[base - 1];\n            std::vector<ApVal> av; av.reserve(fc + 1 + _lm.vals.size()); av.push_back(self);\n            for (size_t i = base; i < _stk.size(); ++i) av.push_back(std::move(_stk[i]));\n            for (auto& mv : _lm.vals) av.push_back(mv);\n            _stk.resize(base - 1);\n            ApVal fn = self.get(ApVal::str({}(mk_i, _mk)));\n            ApMulti res = fn.call(av);\n            if (wm == 0) _stk.push_back(res.first());\n            else if (wm == 1) _lm = std::move(res);\n", id_dec_s));
    push_case(&mut case_blocks, comp.rng, isa.dispatch_key(isa.code_of(Op::GetMulti)),
        "            uint16_t ix = _ru16(); _stk.push_back(_lm.at(ix));\n".to_string());
    push_case(&mut case_blocks, comp.rng, isa.dispatch_key(isa.code_of(Op::Return)),
        "            uint16_t rc = _ru16();\n            if (rc == 0) return ApMulti();\n            size_t base = _stk.size() - rc;\n            return ApMulti(std::vector<ApVal>(_stk.begin() + base, _stk.end()));\n".to_string());
    push_case(&mut case_blocks, comp.rng, isa.dispatch_key(isa.code_of(Op::ReturnVarArg)),
        "            uint16_t fc = _ru16();\n            size_t base = _stk.size() - fc;\n            std::vector<ApVal> rv(_stk.begin() + base, _stk.end());\n            for (auto& mv : _lm.vals) rv.push_back(mv);\n            return ApMulti(std::move(rv));\n".to_string());
    push_case(&mut case_blocks, comp.rng, isa.dispatch_key(isa.code_of(Op::Pop)),
        "            if (!_stk.empty()) _stk.pop_back();\n".to_string());
    push_case(&mut case_blocks, comp.rng, isa.dispatch_key(isa.code_of(Op::Dup)),
        "            _stk.push_back(_stk.empty() ? ApVal::nil() : _stk.back());\n".to_string());

    // --- 10 个随机干扰死操作码（带真实感栈/MBA 操作迷惑静态分析器） ---
    for &db in &isa.decoy_bytes {
        let dk = isa.dispatch_key(db);
        let c1 = comp.rng.next_u64();
        let c2 = comp.rng.next_u64();
        let fake_body = format!(
            "            volatile uint64_t _t = ((_st ^ 0x{:016x}ULL) + 2ULL * (_st & 0x{:016x}ULL)) ^ _pc;\n            _st = {}(_t ^ 0x{:016x}ULL);\n            if ((_t & 3ULL) == 7ULL) _stk.push_back(ApVal::num(double(_t)));\n",
            c1, c1, id_mix, c2
        );
        push_case(&mut case_blocks, comp.rng, dk, fake_body);
    }

    // 乱序排列所有 case 块
    case_blocks.sort_by_key(|(k, _)| *k);

    // 8. 静默反调试/反 Frida 探测代码（全部路径与关键字编译期加密，检测到异常不直接 exit，而是静默返回非零盐破坏主密钥）
    let s_proc_status = emit_inline_obf_str(comp.rng, "/proc/self/status");
    let s_tracer = emit_inline_obf_str(comp.rng, "TracerPid:");
    let s_proc_maps = emit_inline_obf_str(comp.rng, "/proc/self/maps");
    let s_frida1 = emit_inline_obf_str(comp.rng, "frida");
    let s_frida2 = emit_inline_obf_str(comp.rng, "gum-js-loop");
    let anti_salt1 = comp.rng.next_u64() | 1;
    let anti_salt2 = comp.rng.next_u64() | 1;

    // 9. 组装完整零特征 C++20 源码
    let mut cpp = String::with_capacity(code_blob.len() * 6 + str_blob.len() * 6 + 16384);
    cpp.push_str(&format!("#define AUTOPLAY_TARGET_ABI \"{}\"\n", abi));
    cpp.push_str("#define AUTOPLAY_STEALTH_BUILD 1\n");
    cpp.push_str("#include \"ap_aot_runtime.hpp\"\n\n");
    cpp.push_str("using namespace ap_aot;\n\n");
    cpp.push_str(&format!("namespace {} {{\n\n", id_ns));

    // SplitMix64 混淆函数
    cpp.push_str(&format!(
        "static inline uint64_t {}(uint64_t x) {{\n    x ^= x >> 30;\n    x *= 0xbf58476d1ce4e5b9ULL;\n    x ^= x >> 27;\n    x *= 0x94d049bb133111ebULL;\n    return x ^ (x >> 31);\n}}\n\n",
        id_mix
    ));

    // 静默反调试/反注入探针
    cpp.push_str(&format!(
        r#"static uint64_t {}() {{
    uint64_t d = 0;
    std::string sp = {};
    if (FILE* f = std::fopen(sp.c_str(), "r")) {{
        std::string tp = {};
        char buf[256];
        while (std::fgets(buf, sizeof(buf), f)) {{
            if (std::strncmp(buf, tp.c_str(), tp.size()) == 0) {{
                long pid = std::strtol(buf + tp.size(), nullptr, 10);
                if (pid != 0) d ^= (uint64_t(pid) * 0x{:016x}ULL);
                break;
            }}
        }}
        std::fclose(f);
    }}
    std::string mp = {};
    if (FILE* f = std::fopen(mp.c_str(), "r")) {{
        std::string f1 = {};
        std::string f2 = {};
        char buf[512];
        while (std::fgets(buf, sizeof(buf), f)) {{
            if (std::strstr(buf, f1.c_str()) || std::strstr(buf, f2.c_str())) {{
                d ^= 0x{:016x}ULL;
                break;
            }}
        }}
        std::fclose(f);
    }}
    return d;
}}

"#,
        id_chk, s_proc_status, s_tracer, anti_salt1, s_proc_maps, s_frida1, s_frida2, anti_salt2
    ));

    // MBA 主密钥动态派生（编译器无法折叠，且叠加静默反调试盐）
    cpp.push_str(&format!(
        r#"static uint64_t {}() {{
    volatile uint64_t a = 0x{:016x}ULL;
    volatile uint64_t b = 0x{:016x}ULL;
    volatile uint64_t c = 0x{:016x}ULL;
    volatile uint64_t d = 0x{:016x}ULL;
    uint64_t s1 = (a ^ b) + ((a & b) << 1);
    uint64_t s2 = (c | d) + (c & d);
    uint64_t k = (s1 | s2) - (s1 & s2);
    return k ^ {}();
}}

"#,
        id_keyfn, p0, p1, p2, p3, id_chk
    ));

    // 加密字节码数据块
    cpp.push_str(&format!(
        "static const uint8_t {}[] = {{\n    {}\n}};\n\n",
        id_cblob,
        if code_blob.is_empty() { "0".to_string() } else { fmt_u8_array(&code_blob) }
    ));

    // 加密字符串数据块与索引表
    cpp.push_str(&format!(
        "static const uint8_t {}[] = {{\n    {}\n}};\n\n",
        id_sblob,
        if str_blob.is_empty() { "0".to_string() } else { fmt_u8_array(&str_blob) }
    ));
    cpp.push_str(&format!(
        "struct {} {{ uint32_t o; uint32_t l; uint64_t s; }};\nstatic const {} {}_t[] = {{\n",
        id_smeta, id_smeta, id_smeta
    ));
    if str_meta.is_empty() {
        cpp.push_str("    {0, 0, 0}\n");
    } else {
        for (o, l, s) in &str_meta {
            cpp.push_str(&format!("    {{{}u, {}u, 0x{:016x}ULL}},\n", o, l, s));
        }
    }
    cpp.push_str("};\n\n");

    // 加密数字常量表
    cpp.push_str(&format!(
        "struct {} {{ uint64_t v; uint64_t s; }};\nstatic const {} {}_t[] = {{\n",
        id_nmeta, id_nmeta, id_nmeta
    ));
    if num_enc.is_empty() {
        cpp.push_str("    {0ULL, 0ULL}\n");
    } else {
        for (v, s) in &num_enc {
            cpp.push_str(&format!("    {{0x{:016x}ULL, 0x{:016x}ULL}},\n", v, s));
        }
    }
    cpp.push_str("};\n\n");

    // 函数原型元数据表
    cpp.push_str(&format!(
        "struct {} {{ uint32_t o; uint32_t l; uint64_t s; uint16_t np; uint16_t ml; uint8_t va; }};\nstatic const {} {}[] = {{\n",
        id_proto_st, id_proto_st, id_ptab
    ));
    for (p, (off, len)) in comp.protos.iter().zip(proto_spans.iter()) {
        cpp.push_str(&format!(
            "    {{{}u, {}u, 0x{:016x}ULL, {}u, {}u, {}u}},\n",
            off,
            len,
            p.func_salt,
            p.num_params,
            p.max_locals,
            if p.is_vararg { 1 } else { 0 }
        ));
    }
    cpp.push_str("};\n\n");

    // 字符串/数字按需解密函数
    cpp.push_str(&format!(
        r#"static std::string {}(uint16_t idx, uint64_t mk) {{
    const auto& m = {}_t[idx];
    std::string out(m.l, '\0');
    uint64_t ks = {}(mk ^ m.s ^ (uint64_t(idx) * 0x9e3779b97f4a7c15ULL));
    for (uint32_t i = 0; i < m.l; ++i) {{
        if ((i & 7u) == 0 && i > 0) ks = {}(ks ^ uint64_t(i));
        out[i] = static_cast<char>({}[m.o + i] ^ static_cast<uint8_t>((ks >> ((i & 7u) * 8u)) & 0xFFu));
    }}
    return out;
}}

static double {}(uint16_t idx, uint64_t mk) {{
    const auto& m = {}_t[idx];
    uint64_t raw = m.v ^ {}(mk ^ m.s ^ (uint64_t(idx) * 0xbf58476d1ce4e5b9ULL));
    double dv = 0.0;
    std::memcpy(&dv, &raw, sizeof(double));
    return dv;
}}

"#,
        id_dec_s, id_smeta, id_mix, id_mix, id_sblob, id_dec_n, id_nmeta, id_mix
    ));

    // 多态虚拟执行引擎
    cpp.push_str(&format!(
        r#"static ApMulti {}(uint16_t pid, const std::vector<std::shared_ptr<ApVal>>& _upv, const std::vector<ApVal>& _args, uint64_t _mk) {{
    const auto& pr = {}[pid];
    const uint8_t* _code = {} + pr.o;
    const uint32_t _len = pr.l;
    const uint64_t _fsalt = pr.s;

    auto _anchor = [&](uint32_t p) -> uint64_t {{
        uint64_t pm = uint64_t(p) * 0x{:016x}ULL + 0x{:016x}ULL;
        return {}(_mk ^ _fsalt ^ pm);
    }};

    uint32_t _pc = 0;
    uint64_t _st = _anchor(0);

    auto _ru8 = [&]() -> uint8_t {{
        if (_pc >= _len) return 0;
        uint8_t enc = _code[_pc];
        uint8_t pl = enc ^ static_cast<uint8_t>((_st >> 8) & 0xFFu);
        _pc++;
        _st = {}(_st ^ (uint64_t(pl) * 0x{:016x}ULL) ^ (uint64_t(_pc) * 0x{:016x}ULL));
        return pl;
    }};
    auto _ru16 = [&]() -> uint16_t {{
        uint16_t b0 = _ru8(); uint16_t b1 = _ru8();
        return static_cast<uint16_t>(b0 | (b1 << 8));
    }};
    auto _ru32 = [&]() -> uint32_t {{
        uint32_t b0 = _ru8(); uint32_t b1 = _ru8(); uint32_t b2 = _ru8(); uint32_t b3 = _ru8();
        return b0 | (b1 << 8) | (b2 << 16) | (b3 << 24);
    }};

    std::vector<std::shared_ptr<ApVal>> _loc(pr.ml);
    for (uint16_t i = 0; i < pr.np && i < pr.ml; ++i) {{
        _loc[i] = std::make_shared<ApVal>(i < _args.size() ? _args[i] : ApVal::nil());
    }}
    std::vector<ApVal> _va;
    if (pr.va && _args.size() > pr.np) {{
        _va.assign(_args.begin() + pr.np, _args.end());
    }}
    std::vector<ApVal> _stk;
    _stk.reserve(32);
    ApMulti _lm;

    auto _pop = [&]() -> ApVal {{
        if (_stk.empty()) return ApVal::nil();
        ApVal v = std::move(_stk.back());
        _stk.pop_back();
        return v;
    }};

    while (_pc < _len) {{
        uint8_t _op = _ru8();
        uint16_t _dk = static_cast<uint16_t>((uint32_t(_op) * {}u + {}u) & 0xFFFFu);
        switch (_dk) {{
"#,
        id_exec,
        id_ptab,
        id_cblob,
        isa.anchor_c1,
        isa.anchor_c2,
        id_mix,
        id_mix,
        isa.roll_c1,
        isa.roll_c2,
        isa.dispatch_mul,
        isa.dispatch_add
    ));

    for (_, blk) in &case_blocks {
        cpp.push_str(blk);
    }

    cpp.push_str("        default: return ApMulti();\n        }\n    }\n    return ApMulti();\n}\n\n");

    // 随机化入口引导函数（彻底无 ap_entry_chunk）
    cpp.push_str(&format!("static void {}() {{\n    uint64_t mk = {}();\n", id_boot, id_keyfn));
    for (name_k, pid) in &mod_entries {
        cpp.push_str(&format!(
            "    env().embeddedModules[{}({}u, mk)] = [mk]() -> ApMulti {{ return {}({}u, {{}}, {{}}, mk); }};\n",
            id_dec_s, name_k, id_exec, pid
        ));
    }
    cpp.push_str(&format!(
        "    (void){}({}u, {{}}, {{}}, mk);\n}}\n\n",
        id_exec, main_proto_idx
    ));
    cpp.push_str(&format!("}} // namespace {}\n\n", id_ns));
    cpp.push_str(&format!(
        "int main(int argc, char** argv) {{\n    return runAotMain(argc, argv, &{}::{});\n}}\n",
        id_ns, id_boot
    ));

    Ok(cpp)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::lua_aot::parse_lua_file;

    #[test]
    fn test_vmp_compile_re_script() {
        let script = r#"
local SECRET_TOKEN = "AP-VIP-9988-SUPER-SECRET-KEY"
local MAGIC_A = 0x1337C0DE
local MAGIC_B = 0xDEADBEEF

local function hash_mix(s, seed)
    local h = seed
    for i = 1, #s do
        local b = string.byte(s, i)
        h = bit.bxor(h * 33 + b, bit.rshift(h, 5))
        h = bit.band(h, 0x7FFFFFFF)
    end
    return h
end

local function make_state_machine(base)
    local acc = base
    return function(step)
        acc = bit.bxor(acc + step * 0x45D9F3B, bit.lshift(step, 3))
        acc = bit.band(acc, 0x7FFFFFFF)
        return string.format("%08X", acc)
    end
end

local w, h, dpi, rot = device.GetDisplayInfo(0)
print("[VMP-Test] 设备信息:", w, h, "dpi=" .. tostring(dpi), "rot=" .. tostring(rot))

local sig = hash_mix(SECRET_TOKEN, MAGIC_A)
print("[VMP-Test] 授权签名:", string.format("%08X", sig))

local sm = make_state_machine(bit.bxor(sig, MAGIC_B))
local results = {}
for i = 1, 3 do
    local r = sm(i)
    results[i] = i .. ":" .. r
    print("[VMP-Test] 状态机步进 ->", r)
end
print("[VMP-Test] 汇总:", table.concat(results, " | "))

local lock = thread.lock()
local ch = thread.channel(8)
local shared_sum = 0
local t = thread.start(function()
    for i = 1, 5 do
        lock:with(function()
            shared_sum = shared_sum + i * 10
        end)
        ch:send("msg_" .. i)
    end
end)
t:join()
local msgs = {}
for i = 1, 5 do
    msgs[i] = ch:recv()
end
print("[VMP-Test] 多线程汇总:", shared_sum, table.concat(msgs, ","))

local ok, err = pcall(function()
    error("intentional_pcall_test")
end)
print("[VMP-Test] pcall:", ok, tostring(err))
"#;
        let out_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target");
        let tmp_lua = out_dir.join("ap_vmp_test_entry.lua");
        std::fs::write(&tmp_lua, script).unwrap();
        let ast = parse_lua_file(&tmp_lua).expect("parse lua");
        let cpp = compile_project_to_vmp_cpp(&ast, &[], "x86_64").expect("compile vmp");
        let tmp_cpp = out_dir.join("ap_vmp_test_out.cpp");
        std::fs::write(&tmp_cpp, &cpp).unwrap();
        assert!(!cpp.contains("AP-VIP-9988-SUPER-SECRET-KEY"));
        assert!(!cpp.contains("ap_entry_chunk"));
        assert!(!cpp.contains("1337C0DE"));
        assert!(!cpp.contains("DEADBEEF"));
        println!("Generated VMP C++ -> {} ({} bytes)", tmp_cpp.display(), cpp.len());
    }
}

