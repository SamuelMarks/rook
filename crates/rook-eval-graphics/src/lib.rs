// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Clean-room R 4.6 `grDevices::`, Base `graphics::`, and `grid::` display-list plotting builtins.

/// R 4.6 `grDevices::`, Base `graphics::`, and `grid::` builtin engine and scene-IR dispatchers.
///
pub mod graphics_builtins;

use rook_eval_core::ports::{EvalGraphicsPort, TaggedArgs};
use rook_eval_core::value::FlowResult;
use rook_eval_core::vm::Vm;

/// Stateless hexagonal adapter implementing [`EvalGraphicsPort`] for `rook-eval-graphics`.
#[derive(Debug, Clone, Copy, Default)]
pub struct GraphicsDomainAdapter;

impl EvalGraphicsPort for GraphicsDomainAdapter {
    /// Returns `true` when `name` is a `grDevices::`, `graphics::`, or `grid::` builtin.
    ///
    /// # Arguments
    /// * `name` - Candidate builtin name.
    ///
    /// # Returns
    /// `true` if `name` is handled by `rook-eval-graphics`.
    fn is_graphics_builtin(&self, name: &str) -> bool {
        graphics_builtins::is_graphics_builtin_name(name)
    }

    /// Evaluates a `grDevices::`, `graphics::`, or `grid::` builtin call.
    ///
    /// # Arguments
    /// * `vm` - Active [`Vm`].
    /// * `name` - Builtin function name.
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `env_id` - Active caller environment id.
    ///
    /// # Returns
    /// Builtin evaluation [`FlowResult`].
    ///
    /// # Errors
    /// Propagates device (`E1501`), viewport (`E1502`), I/O, or argument coercion errors.
    fn eval_graphics_builtin(
        &self,
        vm: &mut Vm,
        name: &str,
        args: &TaggedArgs,
        env_id: u32,
    ) -> FlowResult {
        graphics_builtins::eval_graphics_builtin(vm, name, args, env_id)
    }

    /// Evaluates NSE `curve(expr, from, to, ...)` capturing `expr` unevaluated when appropriate.
    ///
    /// # Arguments
    /// * `vm` - Active [`Vm`].
    /// * `raw_args` - Unevaluated `(optional_tag, RVal)` call arguments.
    /// * `env_id` - Caller lexical environment id.
    ///
    /// # Returns
    /// Invisible `list(x, y)` [`FlowResult`].
    ///
    /// # Errors
    /// Propagates expression evaluation or plotting errors.
    fn eval_curve_nse_special(
        &self,
        vm: &mut Vm,
        raw_args: &TaggedArgs,
        env_id: u32,
    ) -> FlowResult {
        graphics_builtins::eval_curve_nse_special(vm, raw_args, env_id)
    }

    /// Drains the latest binary `RKCV\x01` `Canvas2D` stream produced by `wasmCanvasDevice()`.
    ///
    /// # Arguments
    /// * `vm` - Active [`Vm`].
    ///
    /// # Returns
    /// Encoded `RKCV\x01` binary scene frame bytes.
    fn take_wasm_canvas_stream(&self, vm: &mut Vm) -> Vec<u8> {
        graphics_builtins::take_wasm_canvas_stream(vm)
    }
}
