// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Pure-Rust operand/control-frame stack typechecker and structural `.wasm` validator (`rook-codegen::wasm_emit::validator`).

use super::{
    TypedWasmModule, Unvalidated, Validated, WASM_MAGIC, WASM_VERSION, WasmDefinedFunc,
    WasmExportKind, WasmFuncType, WasmGlobal, WasmImportKind, WasmInstr, WasmMemoryLimits,
    WasmModule, WasmValType, decode_uleb128_u32, wasm_mod_err,
};
use rook_error::RookResult;

/// Validates a [`WasmModule`] and transitions it from [`Unvalidated`] to [`Validated`].
///
/// # Arguments
/// * `unvalidated` - [`TypedWasmModule<Unvalidated>`] to verify.
///
/// # Returns
/// [`TypedWasmModule<Validated>`] on success.
///
/// # Errors
/// Returns [`rook_error::RookError::WasmModuleInvalid`] (`E0905`) if any structural or operand-stack invariant fails.
pub fn validate_wasm_module(
    unvalidated: TypedWasmModule<Unvalidated>,
) -> RookResult<TypedWasmModule<Validated>> {
    unvalidated.validate()
}

/// Validates a serialized `.wasm` binary buffer's magic header, version, monotonic section order,
/// and section payload bounds.
///
/// # Arguments
/// * `bytes` - Raw `.wasm` binary slice.
///
/// # Returns
/// `Ok(())` when header and section framing conform to W3C WebAssembly 2.0/3.0.
///
/// # Errors
/// Returns [`rook_error::RookError::WasmModuleInvalid`] (`E0905`) on bad magic/version, out-of-order sections, or truncated payloads.
pub fn validate_wasm_binary_header(bytes: &[u8]) -> RookResult<()> {
    if bytes.len() < 8 || bytes.get(0..4) != Some(&WASM_MAGIC) {
        return Err(wasm_mod_err("header", "missing \\0asm magic header"));
    }
    if bytes.get(4..8) != Some(&WASM_VERSION) {
        return Err(wasm_mod_err(
            "header",
            "unsupported WebAssembly binary version",
        ));
    }
    let mut pos: usize = 8;
    let mut last_non_custom_sec: u8 = 0;
    while let Some(&sec_id) = bytes.get(pos) {
        pos = pos.saturating_add(1);
        if sec_id > 12 {
            return Err(wasm_mod_err(
                "header",
                format!("unknown WebAssembly section id {sec_id}"),
            ));
        }
        if sec_id != 0 {
            if sec_id <= last_non_custom_sec {
                return Err(wasm_mod_err(
                    "header",
                    format!(
                        "out-of-order WebAssembly section {sec_id} after {last_non_custom_sec}"
                    ),
                ));
            }
            last_non_custom_sec = sec_id;
        }
        let (sec_len_u32, after_len) = decode_uleb128_u32(bytes, pos)?;
        let sec_len = usize::try_from(sec_len_u32).unwrap_or(usize::MAX);
        if bytes.len().saturating_sub(after_len) < sec_len {
            return Err(wasm_mod_err(
                "header",
                format!("section {sec_id} payload extends past EOF"),
            ));
        }
        pos = after_len.saturating_add(sec_len);
    }
    Ok(())
}

/// Control-frame descriptor used during operand-stack validation.
#[derive(Debug, Clone, Copy)]
struct ControlFrame {
    /// Kind of frame (`0` = func/block, `1` = loop, `2` = if, `3` = else).
    kind: u8,
    /// Operand stack height at entry to this frame.
    base_height: usize,
    /// Optional result value produced at `end` of this frame.
    end_result: Option<WasmValType>,
    /// Target arity/type expected when branching (`br` / `br_if`) to this frame (`None` for `Loop`).
    label_type: Option<WasmValType>,
    /// `true` after an unconditional `br` / `return` / `return_call` inside this frame.
    unreachable: bool,
}

/// Stateful per-function operand-stack and structured control-flow validator.
struct FuncValidator<'a> {
    /// Parameter + local value types.
    local_tys: Vec<WasmValType>,
    /// Enclosing function return type.
    fn_ret: Option<WasmValType>,
    /// Module-wide imported + defined function signature table.
    all_fn_sigs: &'a [WasmFuncType],
    /// Module globals.
    globals: &'a [WasmGlobal],
    /// Whether linear memory `0` is declared or imported.
    has_mem: bool,
    /// Active value-type operand stack.
    stack: Vec<WasmValType>,
    /// Root function control frame.
    root_frame: ControlFrame,
    /// Nested `block`/`loop`/`if` control-frame stack.
    nested_frames: Vec<ControlFrame>,
}

/// Validates index bounds, memory requirements, and operand stack types across `module`.
///
/// # Arguments
/// * `module` - [`WasmModule`] to verify.
///
/// # Returns
/// `Ok(())` when every section and function body is valid.
///
/// # Errors
/// Returns [`rook_error::RookError::WasmModuleInvalid`] (`E0905`) on any structural or type error.
pub(super) fn validate_wasm_module_ir(module: &WasmModule) -> RookResult<()> {
    let mut all_fn_sigs: Vec<WasmFuncType> = Vec::new();
    let mut mem_count: usize = usize::from(module.memory.is_some());
    for imp in &module.imports {
        match imp.kind {
            WasmImportKind::Func(tidx) => {
                let idx = usize::try_from(tidx).unwrap_or(usize::MAX);
                let Some(sig) = module.types.get(idx) else {
                    return Err(wasm_mod_err(
                        "import",
                        format!("import '{}' references invalid type {tidx}", imp.name),
                    ));
                };
                all_fn_sigs.push(sig.clone());
            }
            WasmImportKind::Memory(lim) => {
                validate_memory_limits(lim)?;
                mem_count = mem_count.saturating_add(1);
            }
        }
    }
    if let Some(lim) = module.memory {
        validate_memory_limits(lim)?;
    }
    if mem_count > 1 {
        return Err(wasm_mod_err(
            "memory",
            "multiple linear memories are not permitted in MVP memory index 0",
        ));
    }
    let mut defined_sigs: Vec<&WasmFuncType> = Vec::with_capacity(module.funcs.len());
    for f in &module.funcs {
        let idx = usize::try_from(f.type_idx).unwrap_or(usize::MAX);
        let Some(sig) = module.types.get(idx) else {
            return Err(wasm_mod_err(
                "type",
                format!(
                    "func '{}' references invalid type {}",
                    f.debug_name, f.type_idx
                ),
            ));
        };
        all_fn_sigs.push(sig.clone());
        defined_sigs.push(sig);
    }
    validate_exports_and_data(module, all_fn_sigs.len(), mem_count > 0)?;
    for (f, sig) in module.funcs.iter().zip(defined_sigs) {
        validate_func_body(f, sig, &all_fn_sigs, &module.globals, mem_count > 0)?;
    }
    Ok(())
}

/// Validates [`WasmMemoryLimits`] (`max >= min` and `shared` requires `max_pages`).
///
/// # Arguments
/// * `lim` - Memory page limits.
///
/// # Returns
/// `Ok(())` when valid.
///
/// # Errors
/// Returns [`rook_error::RookError::WasmModuleInvalid`] (`E0905`) on invalid page limits.
fn validate_memory_limits(lim: WasmMemoryLimits) -> RookResult<()> {
    if lim.shared && lim.max_pages.is_none() {
        return Err(wasm_mod_err(
            "memory",
            "shared WebAssembly memory requires max_pages",
        ));
    }
    if let Some(max_p) = lim.max_pages
        && max_p < lim.min_pages
    {
        return Err(wasm_mod_err("memory", "memory max_pages < min_pages"));
    }
    Ok(())
}

/// Validates export index bounds and data-segment memory availability.
///
/// # Arguments
/// * `module` - [`WasmModule`].
/// * `total_funcs` - Total imported + defined functions.
/// * `has_mem` - `true` when linear memory `0` is present.
///
/// # Returns
/// `Ok(())` when valid.
///
/// # Errors
/// Returns [`rook_error::RookError::WasmModuleInvalid`] (`E0905`) on out-of-bounds export or missing memory.
fn validate_exports_and_data(
    module: &WasmModule,
    total_funcs: usize,
    has_mem: bool,
) -> RookResult<()> {
    for exp in &module.exports {
        let idx = usize::try_from(exp.index).unwrap_or(usize::MAX);
        let bound = match exp.kind {
            WasmExportKind::Func => total_funcs,
            WasmExportKind::Memory => usize::from(has_mem),
            WasmExportKind::Global => module.globals.len(),
        };
        if idx >= bound {
            return Err(wasm_mod_err(
                "export",
                format!(
                    "export '{}' index {} out of bounds ({bound})",
                    exp.name, exp.index
                ),
            ));
        }
    }
    if !module.data_segments.is_empty() && !has_mem {
        return Err(wasm_mod_err(
            "data",
            "data segment requires declared or imported linear memory",
        ));
    }
    Ok(())
}

/// Validates a single [`WasmDefinedFunc`] body for structured control-flow and operand stack typing.
///
/// # Arguments
/// * `func` - Defined function to check.
/// * `sig` - Function signature.
/// * `all_fn_sigs` - Signatures of all imported + defined functions.
/// * `globals` - Module globals.
/// * `has_mem` - `true` when linear memory `0` is available.
///
/// # Returns
/// `Ok(())` when stack-disciplined.
///
/// # Errors
/// Returns [`rook_error::RookError::WasmModuleInvalid`] (`E0905`) on stack underflow, type mismatch, or unbalanced blocks.
fn validate_func_body(
    func: &WasmDefinedFunc,
    sig: &WasmFuncType,
    all_fn_sigs: &[WasmFuncType],
    globals: &[WasmGlobal],
    has_mem: bool,
) -> RookResult<()> {
    let mut local_tys = sig.params.clone();
    local_tys.extend_from_slice(&func.locals);
    let fn_ret = sig.results.first().copied();
    let mut v = FuncValidator {
        local_tys,
        fn_ret,
        all_fn_sigs,
        globals,
        has_mem,
        stack: Vec::new(),
        root_frame: ControlFrame {
            kind: 0,
            base_height: 0,
            end_result: fn_ret,
            label_type: fn_ret,
            unreachable: false,
        },
        nested_frames: Vec::new(),
    };

    for &instr in &func.body {
        v.validate_single_instr(instr)?;
    }

    if !v.nested_frames.is_empty() {
        return Err(wasm_mod_err(
            "code",
            format!("unclosed control block in func '{}'", func.debug_name),
        ));
    }
    if !v.root_frame.unreachable {
        check_frame_exit(&v.stack, 0, fn_ret, &func.debug_name)?;
    }
    Ok(())
}

/// Pops one expected [`WasmValType`] from `stack` (allowing polymorphic underflow when `unreachable`).
///
/// # Arguments
/// * `stack` - Active operand stack.
/// * `base` - Minimum frame height.
/// * `unreachable` - Whether the current control frame is post-branch polymorphic.
/// * `expected` - Expected [`WasmValType`].
///
/// # Returns
/// `Ok(())` when matched.
///
/// # Errors
/// Returns [`rook_error::RookError::WasmModuleInvalid`] (`E0905`) on underflow or type mismatch.
fn pop_expect(
    stack: &mut Vec<WasmValType>,
    base: usize,
    unreachable: bool,
    expected: WasmValType,
) -> RookResult<()> {
    if stack.len() <= base {
        if unreachable {
            return Ok(());
        }
        return Err(wasm_mod_err(
            "stack",
            format!("operand stack underflow expecting {}", expected.wat_name()),
        ));
    }
    let actual = stack.pop().unwrap_or(expected);
    if actual != expected {
        return Err(wasm_mod_err(
            "stack",
            format!(
                "operand type mismatch: expected {}, found {}",
                expected.wat_name(),
                actual.wat_name()
            ),
        ));
    }
    Ok(())
}

/// Verifies that the operand stack above `base` matches `expected_res` at block/function exit.
///
/// # Arguments
/// * `stack` - Operand stack.
/// * `base` - Frame base stack height.
/// * `expected_res` - Optional result value type.
/// * `ctx_name` - Diagnostic context label.
///
/// # Returns
/// `Ok(())` when exact.
///
/// # Errors
/// Returns [`rook_error::RookError::WasmModuleInvalid`] (`E0905`) on arity or type mismatch.
fn check_frame_exit(
    stack: &[WasmValType],
    base: usize,
    expected_res: Option<WasmValType>,
    ctx_name: &str,
) -> RookResult<()> {
    let slice = stack.get(base..).unwrap_or(&[]);
    let ok = expected_res.map_or(slice.is_empty(), |ty| slice == [ty]);
    if ok {
        Ok(())
    } else {
        Err(wasm_mod_err(
            "stack",
            format!("invalid operand stack at exit of '{ctx_name}'"),
        ))
    }
}

impl FuncValidator<'_> {
    /// Returns the active innermost [`ControlFrame`].
    ///
    /// # Returns
    /// Active [`ControlFrame`].
    fn current_frame(&self) -> ControlFrame {
        self.nested_frames
            .last()
            .copied()
            .unwrap_or(self.root_frame)
    }

    /// Marks the active innermost [`ControlFrame`] unreachable and truncates `self.stack` to `base`.
    ///
    /// # Arguments
    /// * `base` - Frame base stack height.
    fn mark_unreachable(&mut self, base: usize) {
        self.stack.truncate(base);
        self.nested_frames
            .last_mut()
            .unwrap_or(&mut self.root_frame)
            .unreachable = true;
    }

    /// Validates `else` transition on the innermost `if` frame.
    ///
    /// # Arguments
    /// * `cur` - Current [`ControlFrame`].
    ///
    /// # Returns
    /// `Ok(())` when valid.
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::WasmModuleInvalid`] (`E0905`) if not inside an `if` block or `then` stack mismatches.
    fn validate_else(&mut self, cur: ControlFrame) -> RookResult<()> {
        if cur.kind != 2 {
            return Err(wasm_mod_err("code", "`else` without matching `if`"));
        }
        if !cur.unreachable {
            check_frame_exit(&self.stack, cur.base_height, cur.end_result, "if-then")?;
        }
        self.stack.truncate(cur.base_height);
        let top = self
            .nested_frames
            .last_mut()
            .unwrap_or(&mut self.root_frame);
        top.kind = 3;
        top.unreachable = false;
        Ok(())
    }

    /// Validates `end` closing the innermost nested control block.
    ///
    /// # Arguments
    /// * `cur` - Current [`ControlFrame`].
    ///
    /// # Returns
    /// Optional block result [`WasmValType`] pushed onto the enclosing stack.
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::WasmModuleInvalid`] (`E0905`) on unmatched `end` or result arity mismatch.
    fn validate_end(&mut self, cur: ControlFrame) -> RookResult<Option<WasmValType>> {
        let Some(ended) = self.nested_frames.pop() else {
            return Err(wasm_mod_err(
                "code",
                "unexpected `end` closing function early",
            ));
        };
        if ended.kind == 2 && ended.end_result.is_some() {
            return Err(wasm_mod_err(
                "code",
                "result-producing `if` requires `else` branch",
            ));
        }
        if !cur.unreachable {
            check_frame_exit(&self.stack, cur.base_height, ended.end_result, "block")?;
        }
        self.stack.truncate(cur.base_height);
        Ok(ended.end_result)
    }

    /// Validates `br <depth>` or `br_if <depth>`.
    ///
    /// # Arguments
    /// * `depth` - Relative target label depth.
    /// * `is_cond` - `true` for `br_if`, `false` for unconditional `br`.
    /// * `cur` - Current [`ControlFrame`].
    ///
    /// # Returns
    /// `Ok(())` when valid.
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::WasmModuleInvalid`] (`E0905`) on out-of-range depth or label type mismatch.
    fn validate_branch(&mut self, depth: u32, is_cond: bool, cur: ControlFrame) -> RookResult<()> {
        if is_cond {
            pop_expect(
                &mut self.stack,
                cur.base_height,
                cur.unreachable,
                WasmValType::I32,
            )?;
        }
        let d = usize::try_from(depth).unwrap_or(usize::MAX);
        let total_frames = self.nested_frames.len().saturating_add(1);
        let Some(target_idx) = total_frames.checked_sub(d.saturating_add(1)) else {
            return Err(wasm_mod_err(
                "code",
                format!("branch depth {depth} exceeds control stack"),
            ));
        };
        let target_ty = if target_idx == 0 {
            self.root_frame.label_type
        } else {
            self.nested_frames
                .get(target_idx.saturating_sub(1))
                .and_then(|f| f.label_type)
        };
        if let Some(lty) = target_ty {
            pop_expect(&mut self.stack, cur.base_height, cur.unreachable, lty)?;
            if is_cond {
                self.stack.push(lty);
            }
        }
        if !is_cond {
            self.mark_unreachable(cur.base_height);
        }
        Ok(())
    }

    /// Validates `call <fidx>` or `return_call <fidx>`.
    ///
    /// # Arguments
    /// * `fidx` - Function index.
    /// * `is_tail` - `true` for `return_call`.
    /// * `cur` - Current [`ControlFrame`].
    ///
    /// # Returns
    /// `Ok(())` when valid.
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::WasmModuleInvalid`] (`E0905`) on bad function index or parameter/return mismatch.
    fn validate_call(&mut self, fidx: u32, is_tail: bool, cur: ControlFrame) -> RookResult<()> {
        let fn_pos = usize::try_from(fidx).unwrap_or(usize::MAX);
        let Some(callee_sig) = self.all_fn_sigs.get(fn_pos) else {
            return Err(wasm_mod_err(
                "code",
                format!("call to out-of-bounds func index {fidx}"),
            ));
        };
        for &pty in callee_sig.params.iter().rev() {
            pop_expect(&mut self.stack, cur.base_height, cur.unreachable, pty)?;
        }
        if is_tail {
            if callee_sig.results.first().copied() != self.fn_ret {
                return Err(wasm_mod_err(
                    "stack",
                    "return_call callee result mismatches caller return type",
                ));
            }
            self.mark_unreachable(cur.base_height);
        } else {
            self.stack.extend_from_slice(&callee_sig.results);
        }
        Ok(())
    }

    /// Validates `drop` or `select`.
    ///
    /// # Arguments
    /// * `is_select` - `true` for `select`, `false` for `drop`.
    /// * `cur` - Current [`ControlFrame`].
    ///
    /// # Returns
    /// `Ok(())` when valid.
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::WasmModuleInvalid`] (`E0905`) on underflow or mismatched `select` arms.
    fn validate_drop_or_select(&mut self, is_select: bool, cur: ControlFrame) -> RookResult<()> {
        let (base, unr) = (cur.base_height, cur.unreachable);
        if !is_select {
            if self.stack.len() <= base {
                if !unr {
                    return Err(wasm_mod_err("stack", "drop on empty operand stack"));
                }
            } else {
                let _ = self.stack.pop();
            }
            return Ok(());
        }
        pop_expect(&mut self.stack, base, unr, WasmValType::I32)?;
        if self.stack.len() >= base.saturating_add(2) {
            let t2 = self.stack.pop().unwrap_or(WasmValType::I32);
            let t1 = self.stack.pop().unwrap_or(WasmValType::I32);
            if t1 != t2 {
                return Err(wasm_mod_err(
                    "stack",
                    "select operands must have identical types",
                ));
            }
            self.stack.push(t1);
        } else if !unr {
            return Err(wasm_mod_err("stack", "select stack underflow"));
        }
        Ok(())
    }

    /// Validates `local.get`, `local.set`, or `local.tee`.
    ///
    /// # Arguments
    /// * `local_id` - Local index.
    /// * `mode` - `0` for `get`, `1` for `set`, `2` for `tee`.
    /// * `cur` - Current [`ControlFrame`].
    ///
    /// # Returns
    /// Optional value type pushed onto the operand stack.
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::WasmModuleInvalid`] (`E0905`) on out-of-bounds local or stack mismatch.
    fn validate_local_op(
        &mut self,
        local_id: u32,
        mode: u8,
        cur: ControlFrame,
    ) -> RookResult<Option<WasmValType>> {
        let slot_pos = usize::try_from(local_id).unwrap_or(usize::MAX);
        let Some(&lty) = self.local_tys.get(slot_pos) else {
            let op_name = if mode == 0 {
                "local.get"
            } else {
                "local.set/tee"
            };
            return Err(wasm_mod_err(
                "code",
                format!("{op_name} out-of-bounds index {local_id}"),
            ));
        };
        if mode == 0 {
            return Ok(Some(lty));
        }
        pop_expect(&mut self.stack, cur.base_height, cur.unreachable, lty)?;
        Ok((mode == 2).then_some(lty))
    }

    /// Validates `global.get` or `global.set`.
    ///
    /// # Arguments
    /// * `global_id` - Global index.
    /// * `is_set` - `true` for `global.set`, `false` for `global.get`.
    /// * `cur` - Current [`ControlFrame`].
    ///
    /// # Returns
    /// Optional value type pushed onto the operand stack.
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::WasmModuleInvalid`] (`E0905`) on out-of-bounds/immutable global or type mismatch.
    fn validate_global_op(
        &mut self,
        global_id: u32,
        is_set: bool,
        cur: ControlFrame,
    ) -> RookResult<Option<WasmValType>> {
        let g_pos = usize::try_from(global_id).unwrap_or(usize::MAX);
        let Some(g) = self.globals.get(g_pos) else {
            let op_name = if is_set { "global.set" } else { "global.get" };
            return Err(wasm_mod_err(
                "code",
                format!("{op_name} out-of-bounds index {global_id}"),
            ));
        };
        if !is_set {
            return Ok(Some(g.val_type));
        }
        if !g.mutable {
            return Err(wasm_mod_err(
                "code",
                format!("global.set on immutable global {global_id}"),
            ));
        }
        pop_expect(
            &mut self.stack,
            cur.base_height,
            cur.unreachable,
            g.val_type,
        )?;
        Ok(None)
    }

    /// Validates a single [`WasmInstr`] against `self.stack`, `self.root_frame`, and `self.nested_frames`.
    ///
    /// # Arguments
    /// * `instr` - Instruction to validate.
    ///
    /// # Returns
    /// `Ok(())` when valid.
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::WasmModuleInvalid`] (`E0905`) on any validation error.
    fn validate_single_instr(&mut self, instr: WasmInstr) -> RookResult<()> {
        let cur = self.current_frame();
        if instr_requires_memory(instr) && !self.has_mem {
            return Err(wasm_mod_err(
                "memory",
                "memory instruction requires linear memory 0",
            ));
        }
        validate_lane_bounds(instr)?;
        let (pops, push_opt) = self.resolve_instr_stack_effect(instr, cur)?;
        for &expected in pops {
            pop_expect(&mut self.stack, cur.base_height, cur.unreachable, expected)?;
        }
        if let Some(out_ty) = push_opt {
            self.stack.push(out_ty);
        }
        Ok(())
    }

    /// Computes `(pops, push_opt)` for `instr` while updating control frames and locals/globals.
    ///
    /// # Arguments
    /// * `instr` - [`WasmInstr`] under validation.
    /// * `cur` - Active [`ControlFrame`].
    ///
    /// # Returns
    /// `(pops_in_pop_order, optional_push)` stack signature.
    ///
    /// # Errors
    /// Propagates control-flow, call, local, or global validation errors.
    fn resolve_instr_stack_effect(
        &mut self,
        instr: WasmInstr,
        cur: ControlFrame,
    ) -> RookResult<(&'static [WasmValType], Option<WasmValType>)> {
        let sig = match instr {
            WasmInstr::Block(res) => self.push_nested_frame_empty(0, res, res),
            WasmInstr::Loop(res) => self.push_nested_frame_empty(1, res, None),
            WasmInstr::If(res) => self.validate_if_open(res, cur)?,
            WasmInstr::Else => self.validate_else_empty(cur)?,
            WasmInstr::End => (&[][..], self.validate_end(cur)?),
            WasmInstr::Br(d) => self.validate_branch_empty(d, false, cur)?,
            WasmInstr::BrIf(d) => self.validate_branch_empty(d, true, cur)?,
            WasmInstr::Return => self.validate_return_empty(cur)?,
            WasmInstr::Call(fidx) => self.validate_call_empty(fidx, false, cur)?,
            WasmInstr::ReturnCall(fidx) => self.validate_call_empty(fidx, true, cur)?,
            WasmInstr::Drop => self.validate_drop_select_empty(false, cur)?,
            WasmInstr::Select => self.validate_drop_select_empty(true, cur)?,
            WasmInstr::LocalGet(id) | WasmInstr::LocalSet(id) | WasmInstr::LocalTee(id) => {
                let mode = u8::from(matches!(instr, WasmInstr::LocalSet(_))).saturating_add(
                    u8::from(matches!(instr, WasmInstr::LocalTee(_))).saturating_mul(2),
                );
                (&[][..], self.validate_local_op(id, mode, cur)?)
            }
            WasmInstr::GlobalGet(id) => (&[][..], self.validate_global_op(id, false, cur)?),
            WasmInstr::GlobalSet(id) => (&[][..], self.validate_global_op(id, true, cur)?),
            WasmInstr::I32Load { .. } | WasmInstr::I32Eqz | WasmInstr::I32Extend8S => {
                (POP_I32, O_I32)
            }
            WasmInstr::I64Load { .. } | WasmInstr::I64ExtendI32S => (POP_I32, O_I64),
            WasmInstr::F64Load { .. } => (POP_I32, O_F64),
            WasmInstr::V128Load { .. } | WasmInstr::I32x4Splat => (POP_I32, O_V128),
            WasmInstr::I32Store { .. } => (POP_I32_2, None),
            WasmInstr::I64Store { .. } => (POP_I64_I32, None),
            WasmInstr::F64Store { .. } => (POP_F64_I32, None),
            WasmInstr::V128Store { .. } => (POP_V128_I32, None),
            WasmInstr::MemoryCopy | WasmInstr::MemoryFill => (POP_I32_3, None),
            WasmInstr::I32Const(_) => (&[][..], O_I32),
            WasmInstr::I64Const(_) => (&[][..], O_I64),
            WasmInstr::F64Const(_) => (&[][..], O_F64),
            WasmInstr::I32Eq
            | WasmInstr::I32LtS
            | WasmInstr::I32GtS
            | WasmInstr::I32LeS
            | WasmInstr::I32GeS
            | WasmInstr::I32Add
            | WasmInstr::I32Sub
            | WasmInstr::I32Mul
            | WasmInstr::I32DivS
            | WasmInstr::I32And
            | WasmInstr::I32Shl => (POP_I32_2, O_I32),
            WasmInstr::I64Eq | WasmInstr::I64LtS | WasmInstr::I64GtS | WasmInstr::I64LeS => {
                (POP_I64_2, O_I32)
            }
            WasmInstr::I64Add | WasmInstr::I64Sub | WasmInstr::I64Mul | WasmInstr::I64DivS => {
                (POP_I64_2, O_I64)
            }
            WasmInstr::F64Eq | WasmInstr::F64Lt | WasmInstr::F64Le => (POP_F64_2, O_I32),
            WasmInstr::F64Abs
            | WasmInstr::F64Neg
            | WasmInstr::F64Ceil
            | WasmInstr::F64Floor
            | WasmInstr::F64Trunc
            | WasmInstr::F64Sqrt => (POP_F64, O_F64),
            WasmInstr::F64Add | WasmInstr::F64Sub | WasmInstr::F64Mul | WasmInstr::F64Div => {
                (POP_F64_2, O_F64)
            }
            WasmInstr::I32WrapI64 => (POP_I64, O_I32),
            WasmInstr::I32TruncSatF64S => (POP_F64, O_I32),
            WasmInstr::F64x2Splat => (POP_F64, O_V128),
            WasmInstr::F64x2ExtractLane(_) => (POP_V128, O_F64),
            WasmInstr::F64x2ReplaceLane(_) => (POP_F64_V128, O_V128),
            WasmInstr::V128AnyTrue => (POP_V128, O_I32),
            WasmInstr::F64x2Ceil
            | WasmInstr::F64x2Floor
            | WasmInstr::F64x2Trunc
            | WasmInstr::F64x2Abs
            | WasmInstr::F64x2Neg
            | WasmInstr::F64x2Sqrt => (POP_V128, O_V128),
            WasmInstr::F64x2Eq
            | WasmInstr::F64x2Lt
            | WasmInstr::F64x2Le
            | WasmInstr::V128And
            | WasmInstr::V128AndNot
            | WasmInstr::V128Or
            | WasmInstr::V128Xor
            | WasmInstr::I32x4Add
            | WasmInstr::I32x4Sub
            | WasmInstr::I32x4Mul
            | WasmInstr::F64x2Add
            | WasmInstr::F64x2Sub
            | WasmInstr::F64x2Mul
            | WasmInstr::F64x2Div
            | WasmInstr::F64x2Pmin
            | WasmInstr::F64x2Pmax => (POP_V128_2, O_V128),
            WasmInstr::V128Bitselect
            | WasmInstr::F64x2RelaxedMadd
            | WasmInstr::F64x2RelaxedNmadd => (POP_V128_3, O_V128),
        };
        Ok(sig)
    }

    /// Pushes a nested [`ControlFrame`] and returns an empty `(&[], None)` stack effect.
    ///
    /// # Arguments
    /// * `kind` - Frame kind (`0` = block, `1` = loop, `2` = if).
    /// * `end_result` - Value produced at `end`.
    /// * `label_type` - Value expected on branch (`None` for `loop`).
    ///
    /// # Returns
    /// Empty stack effect `(&[], None)`.
    fn push_nested_frame_empty(
        &mut self,
        kind: u8,
        end_result: Option<WasmValType>,
        label_type: Option<WasmValType>,
    ) -> (&'static [WasmValType], Option<WasmValType>) {
        self.push_nested_frame(kind, end_result, label_type);
        (&[], None)
    }

    /// Pops the `i32` condition for `WasmInstr::If` and pushes its nested [`ControlFrame`].
    ///
    /// # Arguments
    /// * `res` - Optional result [`WasmValType`].
    /// * `cur` - Enclosing [`ControlFrame`].
    ///
    /// # Returns
    /// Empty stack effect `(&[], None)`.
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::WasmModuleInvalid`] if `i32` condition is missing.
    fn validate_if_open(
        &mut self,
        res: Option<WasmValType>,
        cur: ControlFrame,
    ) -> RookResult<(&'static [WasmValType], Option<WasmValType>)> {
        pop_expect(
            &mut self.stack,
            cur.base_height,
            cur.unreachable,
            WasmValType::I32,
        )?;
        self.push_nested_frame(2, res, res);
        Ok((&[], None))
    }

    /// Validates `WasmInstr::Else` and returns an empty stack effect.
    ///
    /// # Arguments
    /// * `cur` - Current [`ControlFrame`].
    ///
    /// # Returns
    /// Empty stack effect `(&[], None)`.
    ///
    /// # Errors
    /// Propagates [`Self::validate_else`] errors.
    fn validate_else_empty(
        &mut self,
        cur: ControlFrame,
    ) -> RookResult<(&'static [WasmValType], Option<WasmValType>)> {
        self.validate_else(cur)?;
        Ok((&[], None))
    }

    /// Validates `Br` / `BrIf` and returns an empty stack effect.
    ///
    /// # Arguments
    /// * `depth` - Relative label depth.
    /// * `conditional` - `true` for `br_if`.
    /// * `cur` - Current [`ControlFrame`].
    ///
    /// # Returns
    /// Empty stack effect `(&[], None)`.
    ///
    /// # Errors
    /// Propagates [`Self::validate_branch`] errors.
    fn validate_branch_empty(
        &mut self,
        depth: u32,
        conditional: bool,
        cur: ControlFrame,
    ) -> RookResult<(&'static [WasmValType], Option<WasmValType>)> {
        self.validate_branch(depth, conditional, cur)?;
        Ok((&[], None))
    }

    /// Validates `WasmInstr::Return` and marks the current frame polymorphic/unreachable.
    ///
    /// # Arguments
    /// * `cur` - Current [`ControlFrame`].
    ///
    /// # Returns
    /// Empty stack effect `(&[], None)`.
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::WasmModuleInvalid`] if the function return value is missing.
    fn validate_return_empty(
        &mut self,
        cur: ControlFrame,
    ) -> RookResult<(&'static [WasmValType], Option<WasmValType>)> {
        if let Some(rty) = self.fn_ret {
            pop_expect(&mut self.stack, cur.base_height, cur.unreachable, rty)?;
        }
        self.mark_unreachable(cur.base_height);
        Ok((&[], None))
    }

    /// Validates `Call` / `ReturnCall` and returns an empty stack effect.
    ///
    /// # Arguments
    /// * `fidx` - Function index.
    /// * `is_tail` - `true` for `return_call`.
    /// * `cur` - Current [`ControlFrame`].
    ///
    /// # Returns
    /// Empty stack effect `(&[], None)`.
    ///
    /// # Errors
    /// Propagates [`Self::validate_call`] errors.
    fn validate_call_empty(
        &mut self,
        fidx: u32,
        is_tail: bool,
        cur: ControlFrame,
    ) -> RookResult<(&'static [WasmValType], Option<WasmValType>)> {
        self.validate_call(fidx, is_tail, cur)?;
        Ok((&[], None))
    }

    /// Validates `Drop` / `Select` and returns an empty stack effect.
    ///
    /// # Arguments
    /// * `is_select` - `true` for `select`, `false` for `drop`.
    /// * `cur` - Current [`ControlFrame`].
    ///
    /// # Returns
    /// Empty stack effect `(&[], None)`.
    ///
    /// # Errors
    /// Propagates [`Self::validate_drop_or_select`] errors.
    fn validate_drop_select_empty(
        &mut self,
        is_select: bool,
        cur: ControlFrame,
    ) -> RookResult<(&'static [WasmValType], Option<WasmValType>)> {
        self.validate_drop_or_select(is_select, cur)?;
        Ok((&[], None))
    }

    /// Pushes a fresh nested `ControlFrame` at the current stack height.
    ///
    /// # Arguments
    /// * `kind` - Frame kind (`0` = block, `1` = loop, `2` = if).
    /// * `end_result` - Value produced at `end`.
    /// * `label_type` - Value expected on branch (`None` for `loop`).
    fn push_nested_frame(
        &mut self,
        kind: u8,
        end_result: Option<WasmValType>,
        label_type: Option<WasmValType>,
    ) {
        self.nested_frames.push(ControlFrame {
            kind,
            base_height: self.stack.len(),
            end_result,
            label_type,
            unreachable: false,
        });
    }
}

/// Returns `true` when `instr` reads or writes linear memory `0`.
///
/// # Arguments
/// * `instr` - [`WasmInstr`] to inspect.
///
/// # Returns
/// `true` for load, store, `memory.copy`, and `memory.fill` instructions.
const fn instr_requires_memory(instr: WasmInstr) -> bool {
    matches!(
        instr,
        WasmInstr::I32Load { .. }
            | WasmInstr::I64Load { .. }
            | WasmInstr::F64Load { .. }
            | WasmInstr::I32Store { .. }
            | WasmInstr::I64Store { .. }
            | WasmInstr::F64Store { .. }
            | WasmInstr::V128Load { .. }
            | WasmInstr::V128Store { .. }
            | WasmInstr::MemoryCopy
            | WasmInstr::MemoryFill
    )
}

/// Pop signature `[i32]`.
const POP_I32: &[WasmValType] = &[WasmValType::I32];
/// Pop signature `[i64]`.
const POP_I64: &[WasmValType] = &[WasmValType::I64];
/// Pop signature `[f64]`.
const POP_F64: &[WasmValType] = &[WasmValType::F64];
/// Pop signature `[v128]`.
const POP_V128: &[WasmValType] = &[WasmValType::V128];
/// Pop signature `[i32, i32]`.
const POP_I32_2: &[WasmValType] = &[WasmValType::I32, WasmValType::I32];
/// Pop signature `[i32, i32, i32]`.
const POP_I32_3: &[WasmValType] = &[WasmValType::I32, WasmValType::I32, WasmValType::I32];
/// Pop signature `[i64, i32]` (for `i64.store`).
const POP_I64_I32: &[WasmValType] = &[WasmValType::I64, WasmValType::I32];
/// Pop signature `[f64, i32]` (for `f64.store`).
const POP_F64_I32: &[WasmValType] = &[WasmValType::F64, WasmValType::I32];
/// Pop signature `[v128, i32]` (for `v128.store`).
const POP_V128_I32: &[WasmValType] = &[WasmValType::V128, WasmValType::I32];
/// Pop signature `[i64, i64]`.
const POP_I64_2: &[WasmValType] = &[WasmValType::I64, WasmValType::I64];
/// Pop signature `[f64, f64]`.
const POP_F64_2: &[WasmValType] = &[WasmValType::F64, WasmValType::F64];
/// Pop signature `[f64, v128]`.
const POP_F64_V128: &[WasmValType] = &[WasmValType::F64, WasmValType::V128];
/// Pop signature `[v128, v128]`.
const POP_V128_2: &[WasmValType] = &[WasmValType::V128, WasmValType::V128];
/// Pop signature `[v128, v128, v128]`.
const POP_V128_3: &[WasmValType] = &[WasmValType::V128, WasmValType::V128, WasmValType::V128];

/// Push signature `Some(WasmValType::I32)`.
const O_I32: Option<WasmValType> = Some(WasmValType::I32);
/// Push signature `Some(WasmValType::I64)`.
const O_I64: Option<WasmValType> = Some(WasmValType::I64);
/// Push signature `Some(WasmValType::F64)`.
const O_F64: Option<WasmValType> = Some(WasmValType::F64);
/// Push signature `Some(WasmValType::V128)`.
const O_V128: Option<WasmValType> = Some(WasmValType::V128);

/// Validates `f64x2.extract_lane` / `f64x2.replace_lane` immediate lane index bounds (`<= 1`).
///
/// # Arguments
/// * `instr` - [`WasmInstr`] to inspect.
///
/// # Returns
/// `Ok(())` when `instr` has a valid lane index (or is not a lane instruction).
///
/// # Errors
/// Returns [`rook_error::RookError::WasmModuleInvalid`] (`E0905`) if `lane > 1`.
fn validate_lane_bounds(instr: WasmInstr) -> RookResult<()> {
    if let WasmInstr::F64x2ExtractLane(lane) = instr
        && lane > 1
    {
        return Err(wasm_mod_err(
            "code",
            format!("f64x2.extract_lane index {lane} > 1"),
        ));
    }
    if let WasmInstr::F64x2ReplaceLane(lane) = instr
        && lane > 1
    {
        return Err(wasm_mod_err(
            "code",
            format!("f64x2.replace_lane index {lane} > 1"),
        ));
    }
    Ok(())
}
