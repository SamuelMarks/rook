// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Attribute, dimension, `dimnames`, `rownames`/`colnames`, and S3 class/factor builtins.

use crate::arrays::parse_dimnames_arg;
use crate::coerce::{to_chr_vec, to_int_vec};
use crate::core_types::{
    HIDDEN_ENC_ATTR_KEY, RowNamesStorage, as_data_frame_list, extract_sparse_dimnames,
    is_data_frame, is_sparse_s4, set_sparse_dimnames, sparse_dim_rval, sparse_dimnames_rval,
};
use crate::value::{EvalOutput, FlowResult, RVal, rt_err};
use crate::vm::Vm;
use rook_core::RInteger;

impl Vm {
    /// Evaluates attribute, dimension, and S3 class builtins (`names`, `dim`, `dimnames`, `attr`, `structure`, `class`, `factor`).
    ///
    /// # Arguments
    /// * `name` - Builtin name.
    /// * `args` - Evaluated `(optional_tag, RVal)` pairs.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates `NULL` attribute errors or dimension mismatches.
    pub(super) fn eval_attr_class_builtin(
        &mut self,
        name: &str,
        args: Vec<(Option<String>, RVal)>,
        env_id: u32,
    ) -> FlowResult {
        match name {
            "names" | "names<-" | "unname" | "setNames" => self.eval_names_builtin(name, &args),
            "dim" | "nrow" | "ncol" | "dim<-" => self.eval_dim_shape_builtin(name, &args, env_id),
            "dimnames" | "dimnames<-" | "rownames" | "colnames" | "rownames<-" | "colnames<-" => {
                self.eval_dimnames_builtin(name, args, env_id)
            }
            "attr" | "attr<-" | "attributes" | "structure" => {
                self.eval_attr_structure_builtin(name, args, env_id)
            }
            _ => self.eval_class_factor_builtin(name, &args, env_id),
        }
    }

    /// Evaluates `names`, `names<-`, `unname`, and `setNames`.
    ///
    /// # Arguments
    /// * `name` - Builtin name.
    /// * `args` - Evaluated `(optional_tag, RVal)` pairs.
    ///
    /// # Returns
    /// [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates `NULL` target or oversized `names` errors.
    fn eval_names_builtin(&mut self, name: &str, args: &[(Option<String>, RVal)]) -> FlowResult {
        match name {
            "names" => {
                let x = args.first().map_or(&RVal::Null, |(_, v)| v);
                if let RVal::Env(eid) = x {
                    let nms = usize::try_from(*eid)
                        .ok()
                        .and_then(|i| self.envs.get(i))
                        .map_or_default(|e| e.bindings.keys().cloned().map(Some).collect());
                    return Ok(EvalOutput::vis(RVal::chr_vec(nms)));
                }
                if let Some(nms) = x.attrs().and_then(|a| a.names.clone()) {
                    return Ok(EvalOutput::vis(RVal::chr_vec(nms)));
                }
                Ok(EvalOutput::vis(RVal::Null))
            }
            "names<-" => {
                let mut x = args.first().map_or(RVal::Null, |(_, v)| v.clone());
                let val = args.last().map_or(&RVal::Null, |(_, v)| v);
                if matches!(x, RVal::Null) {
                    if matches!(val, RVal::Null) {
                        return Ok(EvalOutput::invis(RVal::Null));
                    }
                    return Err(rt_err("attempt to set an attribute on NULL").into());
                }
                if matches!(val, RVal::Null) {
                    let at = x.attrs_mut(&mut self.cow_copies)?;
                    at.names = None;
                    return Ok(EvalOutput::invis(x));
                }
                let mut nms = to_chr_vec(val)?;
                let x_len = usize::try_from(x.r_len_u64()).unwrap_or(0);
                if nms.len() > x_len {
                    return Err(
                        rt_err("'names' attribute must be the same length as the vector").into(),
                    );
                }
                if nms.len() < x_len {
                    nms.resize(x_len, None);
                }
                let at = x.attrs_mut(&mut self.cow_copies)?;
                at.names = Some(nms);
                Ok(EvalOutput::invis(x))
            }
            "unname" => {
                let mut x = args.first().map_or(RVal::Null, |(_, v)| v.clone());
                if let Ok(at) = x.attrs_mut(&mut self.cow_copies) {
                    at.names = None;
                    at.dimnames = None;
                }
                Ok(EvalOutput::vis(x))
            }
            _ => {
                // `setNames(object, nm)`
                let obj = Self::arg_by_tag_or_pos(args, "object", 0)
                    .cloned()
                    .unwrap_or(RVal::Null);
                let nm = Self::arg_by_tag_or_pos(args, "nm", 1)
                    .cloned()
                    .unwrap_or(RVal::Null);
                let out = self.eval_names_builtin(
                    "names<-",
                    &[(None, obj), (Some("value".to_owned()), nm)],
                )?;
                Ok(EvalOutput::vis(out.value))
            }
        }
    }

    /// Evaluates `dim`, `nrow`, `ncol`, and `dim<-`.
    ///
    /// # Arguments
    /// * `name` - Builtin name.
    /// * `args` - Evaluated `(optional_tag, RVal)` pairs.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates missing/negative/mismatched `dim<-` extent errors.
    fn eval_dim_shape_builtin(
        &mut self,
        name: &str,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        match name {
            "dim" => {
                let x = args.first().map_or(&RVal::Null, |(_, v)| v);
                if is_sparse_s4(x) {
                    return Ok(EvalOutput::vis(sparse_dim_rval(x)));
                }
                if let Some(dims) = x.attrs().and_then(|a| a.dim.as_ref()) {
                    let ints = dims
                        .iter()
                        .map(|&d| {
                            RInteger::from_finite_i32(i32::try_from(d).unwrap_or(0))
                                .unwrap_or(RInteger::NA)
                        })
                        .collect();
                    return Ok(EvalOutput::vis(RVal::int_vec(ints)));
                }
                Ok(EvalOutput::vis(RVal::Null))
            }
            "nrow" | "ncol" => {
                let x = args.first().map_or(&RVal::Null, |(_, v)| v);
                let ax = usize::from(name == "ncol");
                if x.is_object() {
                    let dim_val = self
                        .call_builtin("dim", vec![(None, x.clone())], env_id)?
                        .value;
                    let mut warns = Vec::new();
                    if !matches!(dim_val, RVal::Null)
                        && let Ok(ints) = to_int_vec(&dim_val, &mut warns)
                        && let Some(&ri) = ints.get(ax)
                    {
                        return Ok(EvalOutput::vis(RVal::scalar_int(ri)));
                    }
                    return Ok(EvalOutput::vis(RVal::Null));
                }
                if let Some(d) = x.attrs().and_then(|a| a.dim.as_ref()?.get(ax).copied()) {
                    let ri = RInteger::from_finite_i32(i32::try_from(d).unwrap_or(0))
                        .unwrap_or(RInteger::NA);
                    return Ok(EvalOutput::vis(RVal::scalar_int(ri)));
                }
                Ok(EvalOutput::vis(RVal::Null))
            }
            _ => {
                // `dim<-`
                let mut x = args.first().map_or(RVal::Null, |(_, v)| v.clone());
                let val = args.last().map_or(&RVal::Null, |(_, v)| v);
                if matches!(val, RVal::Null) {
                    let at = x.attrs_mut(&mut self.cow_copies)?;
                    at.dim = None;
                    at.dimnames = None;
                    return Ok(EvalOutput::invis(x));
                }
                let mut warns = Vec::new();
                let ints = to_int_vec(val, &mut warns)?;
                self.flush_warnings(warns, env_id)?;
                if ints.is_empty() {
                    return Err(rt_err("length-0 dimension vector is invalid").into());
                }
                let mut dims = Vec::with_capacity(ints.len());
                let mut prod: usize = 1;
                for item in ints {
                    let Some(k) = item.to_finite_i32() else {
                        return Err(rt_err("the dims contain missing values").into());
                    };
                    let uk = usize::try_from(k)
                        .map_err(|_| rt_err("the dims contain negative values"))?;
                    prod = prod
                        .checked_mul(uk)
                        .ok_or_else(|| rt_err("too many elements"))?;
                    dims.push(uk);
                }
                let x_len = usize::try_from(x.r_len_u64()).unwrap_or(0);
                if prod != x_len {
                    return Err(rt_err("dims do not match the length of object").into());
                }
                let at = x.attrs_mut(&mut self.cow_copies)?;
                at.dim = Some(dims);
                at.dimnames = None;
                at.names = None;
                Ok(EvalOutput::invis(x))
            }
        }
    }

    /// Evaluates `dimnames`, `dimnames<-`, `rownames`, `colnames`, `rownames<-`, and `colnames<-`.
    ///
    /// # Arguments
    /// * `name` - Builtin name.
    /// * `args` - Evaluated `(optional_tag, RVal)` pairs.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates non-array or mismatched `dimnames` extent errors.
    fn eval_dimnames_builtin(
        &mut self,
        name: &str,
        args: Vec<(Option<String>, RVal)>,
        env_id: u32,
    ) -> FlowResult {
        match name {
            "dimnames" => {
                let x = args.first().map_or(&RVal::Null, |(_, v)| v);
                if is_sparse_s4(x) {
                    return Ok(EvalOutput::vis(sparse_dimnames_rval(x)));
                }
                if let Some(lb) = as_data_frame_list(x) {
                    let rn = RowNamesStorage::from_list_box(lb).to_character_rval();
                    let cn = lb
                        .attrs
                        .names
                        .as_ref()
                        .map_or(RVal::Null, |nms| RVal::chr_vec(nms.clone()));
                    return Ok(EvalOutput::vis(RVal::list_with_names(vec![rn, cn], None)));
                }
                if let Some(dn) = x.attrs().and_then(|a| a.dimnames.as_ref()) {
                    let elems = dn
                        .iter()
                        .map(|opt| {
                            opt.as_ref()
                                .map_or(RVal::Null, |v| RVal::chr_vec(v.clone()))
                        })
                        .collect();
                    let dnn = x
                        .attrs()
                        .and_then(|a| a.custom.get(".dnn"))
                        .and_then(|v| to_chr_vec(v).ok())
                        .filter(|n| n.len() == dn.len());
                    return Ok(EvalOutput::vis(RVal::list_with_names(elems, dnn)));
                }
                Ok(EvalOutput::vis(RVal::Null))
            }
            "dimnames<-" => {
                let mut x = args.first().map_or(RVal::Null, |(_, v)| v.clone());
                let val = args.last().map_or(&RVal::Null, |(_, v)| v);
                if is_sparse_s4(&x) {
                    let updated = set_sparse_dimnames(&x, val, &mut self.cow_copies)?;
                    return Ok(EvalOutput::invis(updated));
                }
                let Some(dims) = x.attrs().and_then(|a| a.dim.clone()) else {
                    return Err(rt_err("'dimnames' applied to non-array").into());
                };
                let parsed = parse_dimnames_arg(val, &dims)?;
                let dnn_names = if let RVal::List(lb) = val {
                    lb.attrs.names.clone()
                } else {
                    None
                };
                let _ = x.attrs_mut(&mut self.cow_copies).map(|at| {
                    if parsed.is_some()
                        && let Some(nms) = dnn_names
                    {
                        at.custom.insert(".dnn".to_owned(), RVal::chr_vec(nms));
                    } else {
                        at.custom.remove(".dnn");
                    }
                    at.dimnames = parsed;
                });
                Ok(EvalOutput::invis(x))
            }
            "rownames" | "colnames" => self.eval_row_or_colnames(name, args, env_id),
            _ => self.eval_row_or_colnames_assign(name, args, env_id),
        }
    }

    /// Evaluates `rownames(x)` and `colnames(x)` across arrays, sparse S4 matrices, and `data.frame`s.
    ///
    /// # Arguments
    /// * `name` - `"rownames"` or `"colnames"`.
    /// * `args` - Evaluated `(optional_tag, RVal)` pairs.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates data-port `row.names` errors.
    fn eval_row_or_colnames(
        &mut self,
        name: &str,
        args: Vec<(Option<String>, RVal)>,
        env_id: u32,
    ) -> FlowResult {
        let x = args.first().map_or(&RVal::Null, |(_, v)| v);
        if is_data_frame(x) {
            if name == "rownames" {
                let data = self.domain_ports.data;
                return data.eval_data_builtin(self, "row.names", args, env_id);
            }
            return self.eval_names_builtin("names", &args);
        }
        let ax = usize::from(name == "colnames");
        if is_sparse_s4(x) {
            if let Some(Some(nms)) = extract_sparse_dimnames(x).and_then(|dn| dn.get(ax).cloned()) {
                return Ok(EvalOutput::vis(RVal::chr_vec(nms)));
            }
            return Ok(EvalOutput::vis(RVal::Null));
        }
        if let Some(Some(nms)) = x.attrs().and_then(|a| a.dimnames.as_ref()?.get(ax)) {
            return Ok(EvalOutput::vis(RVal::chr_vec(nms.clone())));
        }
        Ok(EvalOutput::vis(RVal::Null))
    }

    /// Evaluates `rownames<-(x, value)` and `colnames<-(x, value)`.
    ///
    /// # Arguments
    /// * `name` - `"rownames<-"` or `"colnames<-"`.
    /// * `args` - Evaluated `(optional_tag, RVal)` pairs.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates missing dimensions or length mismatch errors.
    fn eval_row_or_colnames_assign(
        &mut self,
        name: &str,
        args: Vec<(Option<String>, RVal)>,
        env_id: u32,
    ) -> FlowResult {
        if args.first().is_some_and(|(_, v)| is_data_frame(v)) {
            if name == "rownames<-" {
                let data = self.domain_ports.data;
                return data.eval_data_builtin(self, "row.names<-", args, env_id);
            }
            return self.eval_names_builtin("names<-", &args);
        }
        let mut x = args.first().map_or(RVal::Null, |(_, v)| v.clone());
        let val = args.last().map_or(&RVal::Null, |(_, v)| v);
        let ax = usize::from(name == "colnames<-");
        let Some(dims) = x.attrs().and_then(|a| a.dim.clone()) else {
            return Err(
                rt_err("attempt to set rownames/colnames on an object with no dimensions").into(),
            );
        };
        if ax >= dims.len() {
            return Err(rt_err(
                "attempt to set colnames on an object with less than two dimensions",
            )
            .into());
        }
        let new_ax = if matches!(val, RVal::Null) {
            None
        } else {
            let ch = to_chr_vec(val)?;
            if ch.len() != dims.get(ax).copied().unwrap_or(0) {
                return Err(rt_err("length of 'dimnames' not equal to array extent").into());
            }
            Some(ch)
        };
        let _ = x.attrs_mut(&mut self.cow_copies).map(|at| {
            let dn = at.dimnames.get_or_insert_with(|| vec![None; dims.len()]);
            let _ = dn.get_mut(ax).map(|slot| *slot = new_ax);
            if dn.iter().all(Option::is_none) {
                at.dimnames = None;
            }
        });
        Ok(EvalOutput::invis(x))
    }

    /// Evaluates `attr`, `attr<-`, `attributes`, and `structure`.
    ///
    /// # Arguments
    /// * `name` - Builtin name.
    /// * `args` - Evaluated `(optional_tag, RVal)` pairs.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates invalid attribute key or `NULL` assignment errors.
    fn eval_attr_structure_builtin(
        &mut self,
        name: &str,
        args: Vec<(Option<String>, RVal)>,
        env_id: u32,
    ) -> FlowResult {
        match name {
            "attr" => {
                let x = Self::arg_by_tag_or_pos(&args, "x", 0).unwrap_or(&RVal::Null);
                let which_v = Self::arg_by_tag_or_pos(&args, "which", 1).unwrap_or(&RVal::Null);
                let key = to_chr_vec(which_v)?
                    .first()
                    .cloned()
                    .flatten()
                    .ok_or_else(|| rt_err("'which' must be of mode character"))?;
                if matches!(x, RVal::Null) {
                    return Ok(EvalOutput::vis(RVal::Null));
                }
                let res = match key.as_str() {
                    "names" | "dim" | "dimnames" => self
                        .eval_attr_class_builtin(&key, vec![(None, x.clone())], env_id)
                        .map_or(RVal::Null, |o| o.value),
                    "class" => self
                        .eval_attr_class_builtin("oldClass", vec![(None, x.clone())], env_id)
                        .map_or(RVal::Null, |o| o.value),
                    k if k == HIDDEN_ENC_ATTR_KEY => RVal::Null,
                    _ => self
                        .val_attrs(x)
                        .and_then(|a| a.custom.get(&key).cloned())
                        .unwrap_or(RVal::Null),
                };
                Ok(EvalOutput::vis(res))
            }
            "attr<-" => {
                let mut x = args.first().map_or(RVal::Null, |(_, v)| v.clone());
                let which_v = args.get(1).map_or(&RVal::Null, |(_, v)| v);
                let val = args.last().map_or(RVal::Null, |(_, v)| v.clone());
                let key = to_chr_vec(which_v)?
                    .first()
                    .cloned()
                    .flatten()
                    .ok_or_else(|| rt_err("'which' must be non-empty string"))?;
                self.set_single_attr(&mut x, &key, val, env_id)?;
                Ok(EvalOutput::invis(x))
            }
            "attributes" => {
                let x = args.first().map_or(&RVal::Null, |(_, v)| v);
                Ok(EvalOutput::vis(self.build_attributes_list(x)))
            }
            _ => {
                // `structure(.Data, ...)`
                let mut data = Self::arg_by_tag_or_pos(&args, ".Data", 0)
                    .cloned()
                    .unwrap_or(RVal::Null);
                for (idx, (tag, val)) in args.into_iter().enumerate() {
                    if idx == 0 && tag.as_deref().is_none_or(|t| t == ".Data") {
                        continue;
                    }
                    if let Some(k) = tag
                        && k != ".Data"
                    {
                        self.set_single_attr(&mut data, &k, val, env_id)?;
                    }
                }
                Ok(EvalOutput::vis(data))
            }
        }
    }

    /// Builds the named `list` returned by `attributes(x)` (`NULL` when no visible attributes exist).
    ///
    /// # Arguments
    /// * `x` - Target [`RVal`].
    ///
    /// # Returns
    /// Named `list` [`RVal`] or [`RVal::Null`].
    #[must_use]
    fn build_attributes_list(&self, x: &RVal) -> RVal {
        let Some(at) = self.val_attrs(x) else {
            return RVal::Null;
        };
        if at.is_completely_empty() {
            return RVal::Null;
        }
        let mut elems = Vec::new();
        let mut keys = Vec::new();
        if let Some(nms) = &at.names {
            keys.push(Some("names".to_owned()));
            elems.push(RVal::chr_vec(nms.clone()));
        }
        if let Some(dims) = &at.dim {
            keys.push(Some("dim".to_owned()));
            let iv = dims
                .iter()
                .map(|&d| {
                    RInteger::from_finite_i32(i32::try_from(d).unwrap_or(0)).unwrap_or(RInteger::NA)
                })
                .collect();
            elems.push(RVal::int_vec(iv));
        }
        if let Some(cls) = &at.class {
            keys.push(Some("class".to_owned()));
            elems.push(RVal::chr_vec(cls.iter().cloned().map(Some).collect()));
        }
        for (k, v) in &at.custom {
            if k == ".dnn" || k == HIDDEN_ENC_ATTR_KEY {
                continue;
            }
            keys.push(Some(k.clone()));
            elems.push(v.clone());
        }
        if keys.is_empty() {
            return RVal::Null;
        }
        RVal::list_with_names(elems, Some(keys))
    }

    /// Evaluates `oldClass`, `class`, `class<-`, `oldClass<-`, `unclass`, `inherits`, `levels`, `levels<-`, and `factor`.
    ///
    /// # Arguments
    /// * `name` - Builtin name.
    /// * `args` - Evaluated `(optional_tag, RVal)` slice.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates character coercion or `NULL` class-assignment errors.
    fn eval_class_factor_builtin(
        &mut self,
        name: &str,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        match name {
            "oldClass" => {
                let x = args.first().map_or(&RVal::Null, |(_, v)| v);
                if let Some(cls) = self.val_attrs(x).and_then(|a| a.class.as_ref())
                    && !cls.is_empty()
                {
                    return Ok(EvalOutput::vis(RVal::chr_vec(
                        cls.iter().cloned().map(Some).collect(),
                    )));
                }
                Ok(EvalOutput::vis(RVal::Null))
            }
            "class" => {
                let x = args.first().map_or(&RVal::Null, |(_, v)| v);
                let cls = self.class_of(x);
                Ok(EvalOutput::vis(RVal::chr_vec(
                    cls.into_iter().map(Some).collect(),
                )))
            }
            "class<-" | "oldClass<-" => {
                let mut x = args.first().map_or(RVal::Null, |(_, v)| v.clone());
                let val = args.last().map_or(&RVal::Null, |(_, v)| v);
                let clean_opt = if matches!(val, RVal::Null) {
                    None
                } else {
                    let ch = to_chr_vec(val)?;
                    let clean: Vec<String> = ch.into_iter().flatten().collect();
                    (!clean.is_empty()).then_some(clean)
                };
                if let RVal::Env(eid) = &x {
                    self.env_attrs_mut(*eid)?.class = clean_opt;
                } else {
                    x.attrs_mut(&mut self.cow_copies)?.class = clean_opt;
                }
                Ok(EvalOutput::invis(x))
            }
            "unclass" => {
                let mut x = args.first().map_or(RVal::Null, |(_, v)| v.clone());
                if let RVal::Env(eid) = &x {
                    if let Ok(at) = self.env_attrs_mut(*eid) {
                        at.class = None;
                    }
                } else if !matches!(x, RVal::Null)
                    && let Ok(at) = x.attrs_mut(&mut self.cow_copies)
                {
                    at.class = None;
                }
                Ok(EvalOutput::vis(x))
            }
            "inherits" => {
                let x = Self::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
                let what_v = Self::arg_by_tag_or_pos(args, "what", 1).unwrap_or(&RVal::Null);
                let which = if let Some(wv) = Self::arg_by_tag_or_pos(args, "which", 2) {
                    self.eval_scalar_cond(wv)?
                } else {
                    false
                };
                let what = to_chr_vec(what_v)?;
                Ok(EvalOutput::vis(self.eval_inherits(x, &what, which)))
            }
            "levels" => {
                let x = args.first().map_or(&RVal::Null, |(_, v)| v);
                let lv = x
                    .attrs()
                    .and_then(|a| a.custom.get("levels").cloned())
                    .unwrap_or(RVal::Null);
                Ok(EvalOutput::vis(lv))
            }
            "levels<-" => {
                let mut x = args.first().map_or(RVal::Null, |(_, v)| v.clone());
                let val = args.last().map_or(RVal::Null, |(_, v)| v.clone());
                self.set_single_attr(&mut x, "levels", val, env_id)?;
                Ok(EvalOutput::invis(x))
            }
            _ => Self::eval_factor_constructor(args),
        }
    }

    /// Evaluates `factor(x = character(), levels)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` slice.
    ///
    /// # Returns
    /// `"factor"`-classed integer [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates character coercion errors.
    fn eval_factor_constructor(args: &[(Option<String>, RVal)]) -> FlowResult {
        let x = Self::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
        let chrs = to_chr_vec(x)?;
        let lvls: Vec<String> = if let Some(lv_arg) = Self::arg_by_tag_or_pos(args, "levels", 1) {
            to_chr_vec(lv_arg)?.into_iter().flatten().collect()
        } else {
            let mut uniq: Vec<String> = chrs.iter().flatten().cloned().collect();
            uniq.sort();
            uniq.dedup();
            uniq
        };
        let codes: Vec<RInteger> = chrs
            .into_iter()
            .map(|opt| {
                opt.and_then(|s| lvls.iter().position(|l| *l == s))
                    .and_then(|p| i32::try_from(p.saturating_add(1)).ok())
                    .and_then(RInteger::from_finite_i32)
                    .unwrap_or(RInteger::NA)
            })
            .collect();
        let mut fac = RVal::int_vec(codes);
        let mut cow: u64 = 0;
        let _ = fac.attrs_mut(&mut cow).map(|at| {
            at.custom.insert(
                "levels".to_owned(),
                RVal::chr_vec(lvls.into_iter().map(Some).collect()),
            );
            at.class = Some(vec!["factor".to_owned()]);
        });
        Ok(EvalOutput::vis(fac))
    }

    /// Sets a single named attribute (`names`, `dim`, `dimnames`, `class`, or custom) on `target`.
    ///
    /// # Arguments
    /// * `target` - Mutable [`RVal`].
    /// * `key` - Attribute key.
    /// * `val` - Attribute value (`NULL` removes attribute).
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// `Ok(())` on success.
    ///
    /// # Errors
    /// Propagates `NULL` target or invalid attribute errors.
    pub fn set_single_attr(
        &mut self,
        target: &mut RVal,
        key: &str,
        val: RVal,
        env_id: u32,
    ) -> FlowResult<()> {
        match key {
            "names" | "dim" | "dimnames" | "class" => {
                let setter = format!("{key}<-");
                *target = self
                    .eval_attr_class_builtin(
                        &setter,
                        vec![(None, target.clone()), (Some("value".to_owned()), val)],
                        env_id,
                    )?
                    .value;
            }
            _ => {
                if matches!(target, RVal::Null) && matches!(val, RVal::Null) {
                    return Ok(());
                }
                if let RVal::Env(eid) = target {
                    let at = self.env_attrs_mut(*eid)?;
                    if matches!(val, RVal::Null) {
                        at.custom.remove(key);
                    } else {
                        at.custom.insert(key.to_owned(), val);
                    }
                    return Ok(());
                }
                let at = target.attrs_mut(&mut self.cow_copies)?;
                if matches!(val, RVal::Null) {
                    at.custom.remove(key);
                } else {
                    at.custom.insert(key.to_owned(), val);
                }
            }
        }
        Ok(())
    }
}
