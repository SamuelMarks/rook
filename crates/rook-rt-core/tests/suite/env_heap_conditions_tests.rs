// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Integration tests for `rook-rt-core` environments, promises, COW heap, cycle GC, and conditions.

use rook_core::{EnvId, InternedStr, PromiseId, RComplex, RDouble, RInteger, RLogical, RRaw};
use rook_error::{RookResult, ensure};
use rook_rt_core::{
    AttrTable, ClosureId, CompactSeqDesc, ConditionFrame, ConditionStack, EnvArena, HandlerSpec,
    INLINE_ENV_CAP, OnExitQueue, PromiseArena, PromiseForceStep, RCondition, RefCountWord, RtHeap,
    SeqId, Sexp, SexpTag, SignalResolution, VecData, VecFlags, VecId,
};
use rook_source::SymbolInterner;
use std::collections::BTreeMap;

/// Verifies `EnvArena` inline-to-indexed promotion, locking, `super_assign`, callable lookup,
/// `PromiseArena` cycle detection, `RtHeap` COW zero-copy/duplication, cycle collection, and `ConditionStack`.
///
/// # Returns
/// `Ok(())` when all environment, promise, heap, GC, and condition invariants hold.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
#[test]
fn env_promise_heap_cycle_collector_and_conditions_work_end_to_end() -> RookResult<()> {
    verify_env_arena_bindings_and_callable_lookup()?;
    verify_env_arena_promotion_super_assign_and_promises()?;
    verify_heap_cow_and_releases()?;
    verify_on_exit_and_non_fatal_condition_delivery()?;
    verify_condition_restarts_and_try_catch_unwinds()
}

/// Tests `EnvArena` epoch guards, callable lookup, and inline binding locks.
///
/// # Returns
/// `Ok(())` when inline environment frame invariants hold.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
fn verify_env_arena_bindings_and_callable_lookup() -> RookResult<()> {
    let mut interner = SymbolInterner::new();
    let mut envs = EnvArena::default();
    let plus_sym = interner.intern("+")?;
    let c_sym = interner.intern("c")?;
    envs.watch_base_primitive(plus_sym);

    let dummy_clos = Sexp::closure(ClosureId::MIN);
    envs.define(envs.base_env, c_sym, dummy_clos)?;
    envs.define(envs.base_env, plus_sym, dummy_clos)?;
    ensure(envs.base_guard_epoch == 0, "base_env define keeps epoch 0")?;
    envs.define(envs.global_env, plus_sym, Sexp::int(RInteger::ONE))?;
    ensure(envs.base_guard_epoch == 1, "shadowing '+' bumps epoch")?;

    let child = envs.alloc_env(Some(envs.global_env));
    envs.define(child, c_sym, Sexp::int(RInteger::from_raw_abi(42)))?;
    ensure(
        envs.lookup(child, c_sym)?.tag == SexpTag::IntScalar,
        "var lookup gets 42",
    )?;
    ensure(
        envs.lookup_callable(child, c_sym)? == dummy_clos,
        "callable skips 42",
    )?;
    let missing_sym = interner.intern("nope")?;
    ensure(envs.lookup(child, missing_sym).is_err(), "unbound var err")?;
    ensure(
        envs.lookup_callable(child, missing_sym).is_err(),
        "unbound fn err",
    )?;

    ensure(
        envs.define(child, c_sym, Sexp::int(RInteger::ONE))?
            .is_some(),
        "inline overwrite",
    )?;
    ensure(
        !envs.frame(child)?.bindings.all_values().is_empty(),
        "inline all_values",
    )?;
    ensure(
        envs.frame_mut(child)?.bindings.lock(missing_sym).is_err(),
        "lock missing inline",
    )?;
    envs.frame_mut(child)?.bindings.lock(c_sym)?;
    ensure(
        envs.define(child, c_sym, Sexp::NULL).is_err(),
        "locked inline err",
    )
}

/// Tests `EnvArena` indexed promotion, `super_assign`, OOB guards, and `PromiseArena` forcing.
///
/// # Returns
/// `Ok(())` when indexed promotion, `<<-`, and promise cycle guards succeed.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
fn verify_env_arena_promotion_super_assign_and_promises() -> RookResult<()> {
    let mut interner = SymbolInterner::new();
    let mut envs = EnvArena::default();
    let c_sym = interner.intern("c")?;
    let missing_sym = interner.intern("nope")?;
    let child = envs.alloc_env(Some(envs.global_env));

    for idx in 0..=INLINE_ENV_CAP {
        let s = interner.intern(&format!("v_{idx}"))?;
        envs.define(child, s, Sexp::int(RInteger::ONE))?;
    }
    ensure(
        envs.frame(child)?.bindings.is_indexed(),
        "promoted to Indexed",
    )?;
    let v0 = interner.intern("v_0")?;
    let v_fresh_idx = interner.intern("v_fresh_after_promo")?;
    ensure(
        envs.define(child, v_fresh_idx, Sexp::NULL)?.is_none()
            && envs.define(child, v0, Sexp::NULL)?.is_some(),
        "indexed fresh insert and overwrite",
    )?;
    ensure(
        envs.frame_mut(child)?.bindings.lock(missing_sym).is_err(),
        "lock missing indexed",
    )?;
    envs.frame_mut(child)?.bindings.lock(v0)?;
    ensure(
        envs.define(child, v0, Sexp::int(RInteger::ZERO)).is_err(),
        "locked indexed err",
    )?;
    ensure(
        envs.frame(child)?.bindings.all_values().len() > INLINE_ENV_CAP,
        "indexed all_values",
    )?;

    let grandchild = envs.alloc_env(Some(child));
    let v1 = interner.intern("v_1")?;
    envs.super_assign(grandchild, v1, Sexp::double(RDouble::ONE))?;
    ensure(
        envs.lookup(child, v1)? == Sexp::double(RDouble::ONE),
        "<<- hit parent",
    )?;
    let fresh_global = interner.intern("g_new")?;
    envs.super_assign(grandchild, fresh_global, Sexp::logical(RLogical::True))?;
    ensure(
        envs.lookup(envs.global_env, fresh_global)? == Sexp::logical(RLogical::True),
        "<<- global",
    )?;

    let oob_env = EnvId::from_zero_index(999).unwrap_or(EnvId::MIN);
    let orphan = envs.alloc_env(Some(oob_env));
    ensure(
        envs.frame(oob_env).is_err()
            && envs.frame_mut(oob_env).is_err()
            && envs.define(oob_env, c_sym, Sexp::NULL).is_err()
            && envs.super_assign(oob_env, c_sym, Sexp::NULL).is_err()
            && envs.super_assign(orphan, c_sym, Sexp::NULL).is_err()
            && envs.lookup(oob_env, c_sym).is_err()
            && envs.lookup_callable(oob_env, c_sym).is_err(),
        "oob env errors",
    )?;

    let mut proms = PromiseArena::new();
    let pid = proms.alloc(77, envs.global_env);
    ensure(
        proms.begin_force(pid)?
            == PromiseForceStep::Evaluate {
                expr_tag: 77,
                env: envs.global_env,
            },
        "first force evaluates",
    )?;
    ensure(
        proms.begin_force(pid).is_err(),
        "recursive force cycle rejected",
    )?;
    proms.abort_force(pid)?;
    ensure(
        matches!(proms.begin_force(pid)?, PromiseForceStep::Evaluate { .. }),
        "abort restores",
    )?;
    proms.complete_force(pid, Sexp::int(RInteger::ONE))?;
    proms.abort_force(pid)?;
    ensure(
        proms.begin_force(pid)? == PromiseForceStep::Memoized(Sexp::int(RInteger::ONE)),
        "memoized force",
    )?;
    ensure(proms.slot(pid).is_ok(), "live prom slot")?;
    proms.slot_mut(pid)?.alive = false;
    ensure(proms.slot(pid).is_err(), "dead prom slot")?;
    let oob_p = PromiseId::from_zero_index(99).unwrap_or(PromiseId::MIN);
    ensure(
        proms.slot(oob_p).is_err()
            && proms.slot_mut(oob_p).is_err()
            && proms.begin_force(oob_p).is_err()
            && proms.complete_force(oob_p, Sexp::NULL).is_err()
            && proms.abort_force(oob_p).is_err(),
        "oob prom methods",
    )
}

/// Tests `RtHeap` COW zero-copy vs shared copy, `AttrTable::is_empty`, and seq materialization.
///
/// # Returns
/// `Ok(())` when all COW and release invariants hold.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
fn verify_heap_cow_and_releases() -> RookResult<()> {
    let mut interner = SymbolInterner::new();
    let mut heap = RtHeap::new();

    let (vid, vsexp) = heap.alloc_vec(VecData::Int(vec![RInteger::ONE, RInteger::ZERO]));
    let u1 = heap.ensure_unique_vec(vid)?;
    ensure(
        u1 == vid && heap.cow_copies() == 0,
        "unique ensure_unique 0 copies",
    )?;
    heap.retain_sexp(vsexp);
    let u_int_copy = heap.ensure_unique_vec(vid)?;
    ensure(
        u_int_copy != vid && heap.cow_copies() == 1,
        "shared atomic COW copy",
    )?;
    heap.release_sexp(Sexp::vector(u_int_copy, VecFlags::default()));
    heap.release_sexp(Sexp::vector(u_int_copy, VecFlags::default()));

    verify_attr_table_empty_arms(&mut interner)?;

    let attr_sym = interner.intern("meta")?;
    let (_, inner_vec) = heap.alloc_vec(VecData::Raw(vec![RRaw::new(1)]));
    let (list_id, list_sexp) = heap.alloc_vec(VecData::List(vec![inner_vec]));
    heap.retain_sexp(inner_vec);
    heap.vec_slot_mut(list_id)?
        .attrs
        .extra
        .insert(attr_sym, vsexp);
    heap.retain_sexp(vsexp);
    heap.retain_sexp(list_sexp);
    let copied_list = heap.ensure_unique_vec(list_id)?;
    ensure(
        copied_list != list_id && heap.cow_copies() == 2,
        "shared list COW copy",
    )?;
    heap.release_sexp(list_sexp);
    heap.release_sexp(Sexp::vector(copied_list, VecFlags::default()));

    let _ = heap.alloc_vec(VecData::Logical(vec![]));
    let _ = heap.alloc_vec(VecData::Double(vec![RDouble::NA]));
    let _ = heap.alloc_vec(VecData::Complex(vec![RComplex::NA]));
    let _ = heap.alloc_vec(VecData::Character(vec![InternedStr::Na]));

    verify_heap_seq_materialization(&mut heap, attr_sym)?;
    verify_release_cascades(&mut heap, &mut interner)?;
    verify_heap_cycle_collector(&mut heap, &mut interner)
}

/// Exercises every short-circuit arm of [`AttrTable::is_empty`].
///
/// # Arguments
/// * `interner` - Mutable [`SymbolInterner`].
///
/// # Returns
/// `Ok(())` when every attribute field toggles `is_empty` as expected.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
fn verify_attr_table_empty_arms(interner: &mut SymbolInterner) -> RookResult<()> {
    let mut at = AttrTable::default();
    ensure(at.is_empty(), "empty AttrTable")?;
    at.extra.insert(interner.intern("e")?, Sexp::NULL);
    ensure(!at.is_empty(), "extra non-empty")?;
    at.extra.clear();
    at.class = Some(vec![]);
    ensure(!at.is_empty(), "class non-empty")?;
    at.class = None;
    at.dimnames = Some(vec![]);
    ensure(!at.is_empty(), "dimnames non-empty")?;
    at.dimnames = None;
    at.dim = Some(vec![1]);
    ensure(!at.is_empty(), "dim non-empty")?;
    at.dim = None;
    at.names = Some(vec![]);
    ensure(!at.is_empty(), "names non-empty")
}

/// Verifies `RtHeap` compact sequence lazy materialization and unique `EnvFrame` release.
///
/// # Arguments
/// * `heap` - Mutable [`RtHeap`].
/// * `attr_sym` - Test symbol for temporary environment binding.
///
/// # Returns
/// `Ok(())` when sequence materialization and temporary frame release succeed.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
fn verify_heap_seq_materialization(
    heap: &mut RtHeap,
    attr_sym: rook_core::SymbolId,
) -> RookResult<()> {
    let (sid_small, seq_sexp) = heap.alloc_seq(CompactSeqDesc::colon(1, 3)?);
    ensure(
        RtHeap::is_compact_seq(seq_sexp) && !RtHeap::is_compact_seq(Sexp::NULL),
        "is_compact_seq",
    )?;
    heap.retain_sexp(seq_sexp);
    let mat_small = heap.materialize_seq_for_mutation(sid_small)?;
    ensure(
        matches!(heap.vec_slot(mat_small)?.data, VecData::Int(_)),
        "small seq -> Int",
    )?;
    heap.release_sexp(seq_sexp);

    let (sid_big, _) = heap.alloc_seq(CompactSeqDesc::colon(3_000_000_000, 3_000_000_002)?);
    let mat_big = heap.materialize_seq_for_mutation(sid_big)?;
    ensure(
        matches!(heap.vec_slot(mat_big)?.data, VecData::Double(_)),
        "64-bit seq -> Double",
    )?;
    heap.release_sexp(Sexp::compact_seq(sid_big));
    let oob_seq_id = SeqId::from_zero_index(999).unwrap_or(SeqId::MIN);
    ensure(
        heap.materialize_seq_for_mutation(oob_seq_id).is_err(),
        "oob seq mat",
    )?;
    let (sid_huge, _) = heap.alloc_seq(CompactSeqDesc::colon(3_000_000_000, 4_000_000_000)?);
    ensure(
        heap.materialize_seq_for_mutation(sid_huge).is_err(),
        "oversized seq mat",
    )?;

    let tmp_env = heap.envs.alloc_env(None);
    heap.envs.define(tmp_env, attr_sym, Sexp::NULL)?;
    heap.release_sexp(Sexp::environment(tmp_env));
    Ok(())
}

/// Exercises reference-count release cascades across promises, closures, S4 objects, and invalid handles.
///
/// # Arguments
/// * `heap` - Mutable [`RtHeap`].
/// * `interner` - Mutable [`SymbolInterner`].
///
/// # Returns
/// `Ok(())` when all release cascades succeed cleanly.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
fn verify_release_cascades(heap: &mut RtHeap, interner: &mut SymbolInterner) -> RookResult<()> {
    let p_un = heap.promises.alloc(1, heap.envs.global_env);
    heap.retain_sexp(Sexp::promise(p_un));
    heap.release_sexp(Sexp::promise(p_un));
    heap.release_sexp(Sexp::promise(p_un));

    let p_ev = heap.promises.alloc(2, heap.envs.global_env);
    let _ = heap.promises.begin_force(p_ev)?;
    heap.promises
        .complete_force(p_ev, Sexp::int(RInteger::ONE))?;
    heap.release_sexp(Sexp::promise(p_ev));

    let cls_sym = interner.intern("C")?;
    let mut s4_map = BTreeMap::new();
    s4_map.insert(cls_sym, Sexp::int(RInteger::ONE));
    let (_, s4_sexp) = heap.alloc_s4(cls_sym, s4_map);
    heap.retain_sexp(s4_sexp);
    heap.release_sexp(s4_sexp);
    heap.release_sexp(s4_sexp);

    let (_, c_sexp) = heap.alloc_closure(vec![], 1, heap.envs.global_env, vec![Sexp::NULL]);
    heap.retain_sexp(c_sexp);
    heap.release_sexp(c_sexp);
    heap.release_sexp(c_sexp);
    heap.release_sexp(c_sexp);
    heap.release_sexp(s4_sexp);
    heap.release_sexp(Sexp::promise(p_ev));
    heap.release_sexp(Sexp::environment(
        EnvId::from_zero_index(999).unwrap_or(EnvId::MIN),
    ));
    let bad = Sexp {
        tag: SexpTag::Vector,
        flags: VecFlags::default(),
        aux: 0,
        hi: 0,
        lo: 0,
    };
    heap.release_sexp(bad);
    heap.retain_sexp(bad);
    heap.retain_sexp(Sexp::NULL);
    Ok(())
}

/// Tests `RtHeap::collect_cycles` reclamation of closure-environment cycles and preservation of live roots.
///
/// # Arguments
/// * `heap` - Mutable [`RtHeap`] containing prior dead slots and new cyclic/live objects.
/// * `interner` - Mutable [`SymbolInterner`].
///
/// # Returns
/// `Ok(())` when cyclic garbage is swept and live/immortal objects remain intact.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
fn verify_heap_cycle_collector(heap: &mut RtHeap, interner: &mut SymbolInterner) -> RookResult<()> {
    let attr_sym = interner.intern("meta")?;
    let cls_sym = interner.intern("C")?;
    let (imm_id, imm_sexp) = heap.alloc_vec(VecData::Double(vec![RDouble::ONE]));
    heap.vec_slot_mut(imm_id)?.header.refcount = RefCountWord::IMMORTAL;

    let cyc_env = heap.envs.alloc_env(Some(heap.envs.global_env));
    let (_, cyc_clos) = heap.alloc_closure(vec![], 99, cyc_env, vec![]);
    let fn_sym = interner.intern("rec_fn")?;
    heap.retain_sexp(cyc_clos);
    heap.envs.define(cyc_env, fn_sym, cyc_clos)?;
    heap.release_sexp(Sexp::environment(cyc_env));
    heap.release_sexp(cyc_clos);
    ensure(
        heap.envs.frame(cyc_env).is_ok(),
        "cycle keeps env alive before GC",
    )?;

    let _ = heap.alloc_seq(CompactSeqDesc::colon(1, 2)?);
    let _ = heap.promises.alloc(9, heap.envs.global_env);
    let _ = heap.alloc_s4(cls_sym, BTreeMap::new());

    let root_env = heap.envs.alloc_env(Some(heap.envs.global_env));
    heap.envs
        .define(root_env, attr_sym, Sexp::int(RInteger::ONE))?;
    let (_, root_seq) = heap.alloc_seq(CompactSeqDesc::colon(1, 2)?);
    let root_prom_un = heap.promises.alloc(3, heap.envs.global_env);
    let root_prom_ev = heap.promises.alloc(4, heap.envs.global_env);
    let _ = heap.promises.begin_force(root_prom_ev)?;
    heap.promises.complete_force(root_prom_ev, Sexp::NULL)?;
    let (_, root_clos) = heap.alloc_closure(vec![], 5, heap.envs.global_env, vec![]);
    let (_, live_s4_obj) = heap.alloc_s4(cls_sym, BTreeMap::new());
    let (_, root_list) = heap.alloc_vec(VecData::List(vec![Sexp::NULL]));
    let bad_sexp = Sexp {
        tag: SexpTag::Vector,
        flags: VecFlags::default(),
        aux: 0,
        hi: 0,
        lo: 0,
    };

    let swept = heap.collect_cycles(&[
        Sexp::NULL,
        Sexp::int(RInteger::ONE),
        Sexp::environment(root_env),
        imm_sexp,
        root_seq,
        Sexp::promise(root_prom_un),
        Sexp::promise(root_prom_un),
        Sexp::promise(root_prom_ev),
        root_clos,
        root_clos,
        live_s4_obj,
        live_s4_obj,
        root_list,
        root_list,
        bad_sexp,
    ]);
    ensure(
        swept >= 5 && heap.envs.frame(cyc_env).is_err() && heap.vec_slot(imm_id).is_ok(),
        "cycle reclaimed by GC and immortal vector preserved",
    )?;
    let oob_vid = VecId::from_zero_index(999).unwrap_or(VecId::MIN);
    ensure(
        heap.vec_slot(oob_vid).is_err()
            && heap.vec_slot_mut(oob_vid).is_err()
            && heap.ensure_unique_vec(oob_vid).is_err()
            && heap
                .seq_slot(SeqId::from_zero_index(999).unwrap_or(SeqId::MIN))
                .is_err(),
        "oob vec and seq methods",
    )
}

/// Tests `OnExitQueue` LIFO/FIFO/replace semantics and `ConditionStack` muffling and delivery.
///
/// # Returns
/// `Ok(())` when `on.exit` and warning/message muffling and delivery invariants hold.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
fn verify_on_exit_and_non_fatal_condition_delivery() -> RookResult<()> {
    let mut q = OnExitQueue::new();
    q.register(Some(10), false, true);
    q.register(Some(20), true, true);
    q.register(Some(5), true, false);
    ensure(q.drain_for_exit() == vec![5, 10, 20], "LIFO + FIFO order")?;
    q.register(Some(99), false, true);
    q.register(None, false, true);
    ensure(q.drain_for_exit().is_empty(), "on.exit() clear")?;

    let mut stack = ConditionStack::new();
    stack.push_calling_handlers(vec![
        HandlerSpec {
            class_name: "condition".to_owned(),
            handler_tag: 200,
        },
        HandlerSpec {
            class_name: "unmatched_cls".to_owned(),
            handler_tag: 299,
        },
    ]);

    stack.push_frame(ConditionFrame::SuppressWarnings);
    let _ = stack.resolve_signal(&RCondition::simple_message("pass_through_warn_sup"));
    stack.push_frame(ConditionFrame::SuppressMessages);
    let w_muf = stack.resolve_signal(&RCondition::simple_warning("w1"));
    ensure(
        matches!(w_muf, SignalResolution::Muffled { .. }),
        "warning muffled",
    )?;
    let m_muf = stack.resolve_signal(&RCondition::simple_message("m1"));
    ensure(
        matches!(m_muf, SignalResolution::Muffled { .. }),
        "message muffled",
    )?;
    let _ = stack.pop_frame();
    let _ = stack.pop_frame();

    let w_del = stack.resolve_signal(&RCondition::simple_warning("w2"));
    ensure(
        matches!(w_del, SignalResolution::DeliveredNonFatal { ref calling_handlers } if calling_handlers == &[200]),
        "warning delivered + calling handler",
    )?;
    let m_del = stack.resolve_signal(&RCondition::simple_message("m2"));
    ensure(
        matches!(m_del, SignalResolution::DeliveredNonFatal { .. }),
        "msg delivered",
    )?;
    ensure(
        stack.emitted_warnings.len() == 1 && stack.emitted_messages.len() == 2,
        "logged",
    )
}

/// Tests `ConditionStack` restarts, `tryCatch` unwinding with `finally` ordering, and uncaught errors.
///
/// # Returns
/// `Ok(())` when restart resolution and `tryCatch` unwind invariants hold.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
fn verify_condition_restarts_and_try_catch_unwinds() -> RookResult<()> {
    let mut stack = ConditionStack::new();
    let r_tok = stack.push_restarts(vec![("use_val".to_owned(), 700)]);
    let _r_inner = stack.push_restarts(vec![("other_r".to_owned(), 701)]);
    let tc_outer = stack.push_try_catch(
        vec![HandlerSpec {
            class_name: "error".to_owned(),
            handler_tag: 100,
        }],
        Some(901),
    );
    let _tc_mid_no_finally = stack.push_try_catch(vec![], None);
    let _tc_inner = stack.push_try_catch(vec![], Some(902));

    let rt0 = stack.resolve_restart("use_val", Sexp::int(RInteger::ONE))?;
    ensure(
        rt0.frame_token == r_tok && rt0.handler_tag == 700,
        "restart resolved",
    )?;

    let err_res = stack.resolve_signal(&RCondition::simple_error("boom"));
    ensure(
        matches!(
            err_res,
            SignalResolution::UnwindToTryCatch {
                frame_token,
                handler_tag: 100,
                ..
            } if frame_token == tc_outer
        ),
        "matched outer tryCatch",
    )?;
    let finallies = stack.unwind_to_token(tc_outer);
    ensure(
        finallies == vec![902, 901],
        "both finally tags collected in order",
    )?;

    ensure(
        stack.resolve_restart("missing_r", Sexp::NULL).is_err(),
        "missing restart err",
    )?;
    let _ = stack.unwind_to_token(r_tok);
    let _ = stack.unwind_to_token(9999);

    let uncaught = stack.resolve_signal(&RCondition::simple_error("fatal"));
    ensure(
        matches!(uncaught, SignalResolution::UncaughtError { .. }),
        "uncaught error",
    )
}

/// Verifies `RtHeap` scratch `f64`/`u64` slab pooling and `trim_scratch_pools`.
///
/// # Returns
/// `Ok(())` when scratch pool checkout, checkin, cap, and trim invariants hold.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
#[test]
fn heap_scratch_slab_pooling_and_trim_cover_all_branches() -> RookResult<()> {
    let mut heap = RtHeap::new();
    let f_a = heap.checkout_scratch_f64(16);
    ensure(f_a.capacity() >= 16, "initial f64 checkout")?;
    heap.checkin_scratch_f64(f_a);
    let f_b = heap.checkout_scratch_f64(8);
    let f_c = heap.checkout_scratch_f64(64);
    heap.checkin_scratch_f64(f_b);
    let f_grown = heap.checkout_scratch_f64(128);
    ensure(
        f_grown.capacity() >= 128 && f_c.capacity() >= 64,
        "f64 reserve on reuse",
    )?;
    for _ in 0..10 {
        heap.checkin_scratch_f64(Vec::with_capacity(4));
    }
    ensure(heap.scratch_f64_pool.len() == 8, "f64 pool capped at 8")?;

    let u_a = heap.checkout_scratch_u64(16);
    heap.checkin_scratch_u64(u_a);
    let u_b = heap.checkout_scratch_u64(8);
    heap.checkin_scratch_u64(u_b);
    let u_grown = heap.checkout_scratch_u64(128);
    ensure(u_grown.capacity() >= 128, "u64 reserve on reuse")?;
    for _ in 0..10 {
        heap.checkin_scratch_u64(Vec::with_capacity(4));
    }
    ensure(heap.scratch_u64_pool.len() == 8, "u64 pool capped at 8")?;

    let (_, dead_s) = heap.alloc_vec(VecData::Double(vec![RDouble::ONE; 32]));
    let _ = heap.alloc_vec(VecData::Double(vec![RDouble::ONE; 4]));
    heap.release_sexp(dead_s);
    heap.trim_scratch_pools();
    ensure(
        heap.scratch_f64_pool.is_empty() && heap.scratch_u64_pool.is_empty(),
        "trim_scratch_pools cleared pools",
    )
}

/// Verifies `alloc_f64_kernel_buf_from_f64` and `read_f64_kernel_buf` across all branches.
///
/// # Returns
/// `Ok(())` when all kernel buffer allocation, read, and release checks succeed.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
#[test]
fn f64_kernel_buf_alloc_from_f64_and_read_cover_all_branches() -> RookResult<()> {
    use rook_rt_core::abi::{
        alloc_f64_kernel_buf_from_f64, read_f64_kernel_buf, rook_rt_release,
        take_f64_kernel_buf_to_rdouble,
    };

    ensure(
        read_f64_kernel_buf(core::ptr::null_mut()).is_none(),
        "null pointer rejected",
    )?;
    let bogus = core::ptr::without_provenance_mut::<u8>(0xDEAD_BEE0);
    ensure(
        read_f64_kernel_buf(bogus).is_none(),
        "untracked non-null pointer rejected",
    )?;

    let empty_ptr = alloc_f64_kernel_buf_from_f64(&[], true);
    ensure(
        read_f64_kernel_buf(empty_ptr) == Some(Vec::new()),
        "empty kernel buf reads back as empty Vec",
    )?;
    rook_rt_release(empty_ptr);
    ensure(
        read_f64_kernel_buf(empty_ptr).is_none(),
        "released buffer removed from table",
    )?;

    let vals = [1.5_f64, -2.25_f64, 8.0_f64];
    let pop_ptr = alloc_f64_kernel_buf_from_f64(&vals, true);
    ensure(
        read_f64_kernel_buf(pop_ptr) == Some(vals.to_vec()),
        "populated kernel buf reads exact f64 elements",
    )?;
    let taken = take_f64_kernel_buf_to_rdouble(pop_ptr);
    ensure(
        taken.is_some_and(|(v, no_na)| v.len() == 3 && no_na),
        "take_f64_kernel_buf_to_rdouble extracts elements",
    )
}
