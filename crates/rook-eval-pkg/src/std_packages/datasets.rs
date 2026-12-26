// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Clean-room synthetic statistical dataset fixtures bundled in `datasets::`.

use rook_core::{RDouble, RInteger, fast_contract_fma_f64};
use rook_eval_core::core_types::{RowCount, RowNamesStorage, build_data_frame_rval};
use rook_eval_core::value::{AtomicStorage, RAttrs, RVal, VecBox};
use std::rc::Rc;

/// Strongly-typed identifier for clean-room statistical datasets bundled in `datasets::`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DatasetKind {
    /// R 4.5+ `penguins`-schema 3-species Antarctic morphometric `data.frame` (`36 x 8`).
    Penguins,
    /// Clean-room 3-species 150-row floral morphometric `data.frame` (`150 x 5`).
    Iris,
    /// Clean-room 32-row, 11-column automotive performance `data.frame` (`32 x 11`).
    Mtcars,
    /// Clean-room `87 x 61` synthetic dual-peak topographic elevation `matrix`.
    Volcano,
    /// Clean-room 6-row exponential biochemical oxygen demand `data.frame` (`Time`, `demand`).
    Bod,
    /// Clean-room 19-row Clausius-Clapeyron vapor pressure `data.frame`.
    Pressure,
    /// Clean-room 31-row cylindrical tree allometry `data.frame` (`Girth`, `Height`, `Volume`).
    Trees,
    /// Clean-room 40-row bimodal geyser interval `data.frame` (`eruptions`, `waiting`).
    Faithful,
}

impl DatasetKind {
    /// All bundled `datasets::` symbol names in deterministic alphabetical order.
    pub const ALL_NAMES: &'static [&'static str] = &[
        "BOD", "faithful", "iris", "mtcars", "penguins", "pressure", "trees", "volcano",
    ];

    /// Resolves a dataset symbol name to its [`DatasetKind`].
    ///
    /// # Arguments
    /// * `name` - Dataset object name.
    ///
    /// # Returns
    /// `Some(DatasetKind)` if bundled in `datasets::`, otherwise `None`.
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "penguins" => Some(Self::Penguins),
            "iris" => Some(Self::Iris),
            "mtcars" => Some(Self::Mtcars),
            "volcano" => Some(Self::Volcano),
            "BOD" => Some(Self::Bod),
            "pressure" => Some(Self::Pressure),
            "trees" => Some(Self::Trees),
            "faithful" => Some(Self::Faithful),
            _ => None,
        }
    }

    /// Materializes this clean-room dataset as an immutable R `data.frame` or `matrix` [`RVal`].
    ///
    /// # Returns
    /// Constructed [`RVal`].
    #[must_use]
    pub fn materialize(self) -> RVal {
        match self {
            Self::Penguins => build_penguins_fixture(),
            Self::Iris => build_iris_fixture(),
            Self::Mtcars => build_mtcars_fixture(),
            Self::Volcano => build_volcano_fixture(),
            Self::Bod => build_bod_fixture(),
            Self::Pressure => build_pressure_fixture(),
            Self::Trees => build_trees_fixture(),
            Self::Faithful => build_faithful_fixture(),
        }
    }
}

/// Constructs an R `factor` vector from 1-based positive integer codes and `levels`.
///
/// # Arguments
/// * `codes_1based` - Slice of 1-based level indices (`>= 1`).
/// * `levels` - Ordered factor level labels.
///
/// # Returns
/// Factor [`RVal`].
fn make_factor_col(codes_1based: &[i32], levels: &[&str]) -> RVal {
    let ints: Vec<RInteger> = codes_1based
        .iter()
        .map(|&c| RInteger::from_finite_i32(c).unwrap_or(RInteger::ONE))
        .collect();
    let lvls: Vec<Option<String>> = levels.iter().map(|s| Some((*s).to_owned())).collect();
    let mut attrs = RAttrs {
        class: Some(vec!["factor".to_owned()]),
        ..RAttrs::default()
    };
    attrs
        .custom
        .insert("levels".to_owned(), RVal::chr_vec(lvls));
    RVal::Atomic(Rc::new(VecBox::new(AtomicStorage::Integer(ints), attrs)))
}

/// Converts a slice of finite `f64` values into a double vector [`RVal`].
///
/// # Arguments
/// * `vals` - Slice of finite `f64` numbers.
///
/// # Returns
/// Double vector [`RVal`].
fn make_dbl_col(vals: &[f64]) -> RVal {
    RVal::dbl_vec(vals.iter().map(|&v| RDouble::from_f64(v)).collect())
}

/// Converts a slice of `i32` values into an integer vector [`RVal`].
///
/// # Arguments
/// * `vals` - Slice of finite 32-bit integers.
///
/// # Returns
/// Integer vector [`RVal`].
fn make_int_col(vals: &[i32]) -> RVal {
    RVal::int_vec(
        vals.iter()
            .map(|&v| RInteger::from_finite_i32(v).unwrap_or(RInteger::ZERO))
            .collect(),
    )
}

/// Builds the R 4.5+ `penguins`-compatible 36-row, 8-column morphometric `data.frame`.
///
/// # Returns
/// `data.frame` with `species`, `island`, `bill_len`, `bill_dep`, `flipper_len`, `body_mass`, `sex`, `year`.
fn build_penguins_fixture() -> RVal {
    let n: usize = 36;
    let mut sp_codes = Vec::with_capacity(n);
    let mut is_codes = Vec::with_capacity(n);
    let mut bill_len = Vec::with_capacity(n);
    let mut bill_dep = Vec::with_capacity(n);
    let mut flipper_len = Vec::with_capacity(n);
    let mut body_mass = Vec::with_capacity(n);
    let mut sex_codes = Vec::with_capacity(n);
    let mut years = Vec::with_capacity(n);

    for idx in 0_u32..36_u32 {
        let sp_idx = idx.checked_div(12).unwrap_or(0);
        let within = idx.checked_rem(12).unwrap_or(0);
        let within_i32 = i32::try_from(within).unwrap_or(0);
        let step = f64::from(within);
        let is_male = within.checked_rem(2) == Some(1);
        let (sp_code, isl_code, bl0, bd0, fl0, bm0) = penguins_species_base(sp_idx, within);
        let male_shift = if is_male { 1.8 } else { 0.0 };
        let male_fl = if is_male { 4_i32 } else { 0_i32 };
        let male_bm = if is_male { 180_i32 } else { 0_i32 };
        sp_codes.push(sp_code);
        is_codes.push(isl_code);
        bill_len.push(fast_contract_fma_f64(step, 0.35, bl0) + male_shift);
        bill_dep.push(fast_contract_fma_f64(
            male_shift,
            0.4,
            fast_contract_fma_f64(step, 0.12, bd0),
        ));
        flipper_len.push(fl0.saturating_add(within_i32).saturating_add(male_fl));
        body_mass.push(
            bm0.saturating_add(within_i32.saturating_mul(45))
                .saturating_add(male_bm),
        );
        sex_codes.push(if is_male { 2_i32 } else { 1_i32 });
        years.push(
            2007_i32.saturating_add(i32::try_from(within.checked_rem(3).unwrap_or(0)).unwrap_or(0)),
        );
    }

    let cols = vec![
        make_factor_col(&sp_codes, &["Adelie", "Chinstrap", "Gentoo"]),
        make_factor_col(&is_codes, &["Biscoe", "Dream", "Torgersen"]),
        make_dbl_col(&bill_len),
        make_dbl_col(&bill_dep),
        make_int_col(&flipper_len),
        make_int_col(&body_mass),
        make_factor_col(&sex_codes, &["female", "male"]),
        make_int_col(&years),
    ];
    let names = vec![
        "species".to_owned(),
        "island".to_owned(),
        "bill_len".to_owned(),
        "bill_dep".to_owned(),
        "flipper_len".to_owned(),
        "body_mass".to_owned(),
        "sex".to_owned(),
        "year".to_owned(),
    ];
    build_data_frame_rval(
        cols,
        names,
        &RowNamesStorage::CompactAuto(RowCount::new(n)),
        None,
    )
}

/// Returns `(species_code, island_code, bill_len0, bill_dep0, flipper0, mass0)` for `penguins`.
///
/// # Arguments
/// * `sp_idx` - 0-based species group index (`0..=2`).
/// * `within` - 0-based row offset within the species group.
///
/// # Returns
/// Baseline morphometric tuple for the species.
fn penguins_species_base(sp_idx: u32, within: u32) -> (i32, i32, f64, f64, i32, i32) {
    match sp_idx {
        0 => (
            1_i32,
            i32::try_from(within.checked_rem(3).unwrap_or(0).saturating_add(1)).unwrap_or(1),
            37.2,
            17.6,
            187_i32,
            3550_i32,
        ),
        1 => (2_i32, 2_i32, 46.8, 17.8, 193_i32, 3620_i32),
        _ => (3_i32, 1_i32, 45.5, 14.4, 214_i32, 4850_i32),
    }
}

/// Builds the clean-room 150-row, 5-column `iris`-schema botanical `data.frame`.
///
/// # Returns
/// `data.frame` (`Sepal.Length`, `Sepal.Width`, `Petal.Length`, `Petal.Width`, `Species`).
fn build_iris_fixture() -> RVal {
    let n: usize = 150;
    let mut sl = Vec::with_capacity(n);
    let mut sw = Vec::with_capacity(n);
    let mut pl = Vec::with_capacity(n);
    let mut pw = Vec::with_capacity(n);
    let mut sp = Vec::with_capacity(n);

    for idx in 0_u32..150_u32 {
        let grp = idx.checked_div(50).unwrap_or(0);
        let k = f64::from(idx.checked_rem(50).unwrap_or(0));
        let wave = (k * 0.37).sin() * 0.25;
        let (code, sl0, sw0, pl0, pw0) = match grp {
            0 => (1_i32, 4.7, 3.3, 1.35, 0.22),
            1 => (2_i32, 5.7, 2.7, 4.10, 1.28),
            _ => (3_i32, 6.4, 2.9, 5.40, 1.98),
        };
        sl.push(fast_contract_fma_f64(k, 0.015, sl0) + wave);
        sw.push(fast_contract_fma_f64(
            wave,
            -0.5,
            fast_contract_fma_f64(k, 0.006, sw0),
        ));
        pl.push(fast_contract_fma_f64(
            wave,
            0.6,
            fast_contract_fma_f64(k, 0.012, pl0),
        ));
        pw.push(fast_contract_fma_f64(
            wave,
            0.2,
            fast_contract_fma_f64(k, 0.005, pw0),
        ));
        sp.push(code);
    }

    let cols = vec![
        make_dbl_col(&sl),
        make_dbl_col(&sw),
        make_dbl_col(&pl),
        make_dbl_col(&pw),
        make_factor_col(&sp, &["setosa", "versicolor", "virginica"]),
    ];
    let names = vec![
        "Sepal.Length".to_owned(),
        "Sepal.Width".to_owned(),
        "Petal.Length".to_owned(),
        "Petal.Width".to_owned(),
        "Species".to_owned(),
    ];
    build_data_frame_rval(
        cols,
        names,
        &RowNamesStorage::CompactAuto(RowCount::new(n)),
        None,
    )
}

/// Builds the clean-room 32-row, 11-column `mtcars`-schema automotive `data.frame`.
///
/// # Returns
/// `data.frame` (`mpg`, `cyl`, `disp`, `hp`, `drat`, `wt`, `qsec`, `vs`, `am`, `gear`, `carb`).
fn build_mtcars_fixture() -> RVal {
    let n: usize = 32;
    let mut cols_raw: [Vec<f64>; 11] = core::array::from_fn(|_| Vec::with_capacity(n));
    let mut row_labels = Vec::with_capacity(n);

    for idx in 0_u32..32_u32 {
        let tier = idx.checked_rem(3).unwrap_or(0);
        let t = f64::from(idx);
        let c_val = match tier {
            0 => 4.0,
            1 => 6.0,
            _ => 8.0,
        };
        let w_val = fast_contract_fma_f64(
            (t * 0.41).sin().abs(),
            0.45,
            fast_contract_fma_f64(c_val, 0.28, 1.8),
        );
        let is_manual = if idx.checked_rem(2) == Some(0) {
            1.0
        } else {
            0.0
        };
        let mpg_base =
            fast_contract_fma_f64(c_val, -0.75, fast_contract_fma_f64(w_val, -4.8, 39.5));
        let row_vals = [
            fast_contract_fma_f64(is_manual, 1.4, mpg_base),
            c_val,
            fast_contract_fma_f64(t, 2.5, c_val * 38.0),
            fast_contract_fma_f64(t, 1.8, c_val * 24.0),
            fast_contract_fma_f64(is_manual, 0.25, fast_contract_fma_f64(c_val, -0.14, 4.35)),
            w_val,
            fast_contract_fma_f64(is_manual, -0.6, fast_contract_fma_f64(c_val, -0.35, 20.5)),
            if tier < 2 { 1.0 } else { 0.0 },
            is_manual,
            if is_manual > 0.5 { 4.0 } else { 3.0 },
            1.0 + f64::from(idx.checked_rem(4).unwrap_or(0)),
        ];
        for (col_buf, val) in cols_raw.iter_mut().zip(row_vals) {
            col_buf.push(val);
        }
        row_labels.push(format!("RookCar_{}", idx.saturating_add(1)));
    }

    let cols: Vec<RVal> = cols_raw.iter().map(|c| make_dbl_col(c)).collect();
    let names = [
        "mpg", "cyl", "disp", "hp", "drat", "wt", "qsec", "vs", "am", "gear", "carb",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    build_data_frame_rval(cols, names, &RowNamesStorage::ExplicitChr(row_labels), None)
}

/// Builds the clean-room `87 x 61` synthetic dual-peak topographic elevation `matrix`.
///
/// # Returns
/// `87 x 61` double `matrix` [`RVal`].
fn build_volcano_fixture() -> RVal {
    let nrow: usize = 87;
    let ncol: usize = 61;
    let mut vals = Vec::with_capacity(nrow.saturating_mul(ncol));
    for c_idx in 0_u32..61_u32 {
        let x = (f64::from(c_idx) - 30.0) / 18.0;
        for r_idx in 0_u32..87_u32 {
            let y = (f64::from(r_idx) - 43.0) / 24.0;
            let r2 = fast_contract_fma_f64(y, y, x * x);
            let peak = fast_contract_fma_f64(101.0, (-1.35 * r2).exp(), 94.0);
            let ridge = fast_contract_fma_f64(-22.0, (-9.0 * r2).exp(), peak);
            vals.push(RDouble::from_f64(ridge.round()));
        }
    }
    let attrs = RAttrs {
        dim: Some(vec![nrow, ncol]),
        ..RAttrs::default()
    };
    RVal::Atomic(Rc::new(VecBox::with_no_na(
        AtomicStorage::Double(vals),
        attrs,
        true,
    )))
}

/// Builds the clean-room 6-row `BOD` biochemical oxygen demand `data.frame`.
///
/// # Returns
/// `data.frame` (`Time`, `demand`).
fn build_bod_fixture() -> RVal {
    let times: [f64; 6] = [1.0, 2.0, 3.0, 4.0, 5.0, 7.0];
    let demands: Vec<f64> = times
        .iter()
        .map(|&t| ((19.8 * (1.0 - (-0.52 * t).exp())) * 10.0).round() / 10.0)
        .collect();
    build_data_frame_rval(
        vec![make_dbl_col(&times), make_dbl_col(&demands)],
        vec!["Time".to_owned(), "demand".to_owned()],
        &RowNamesStorage::CompactAuto(RowCount::new(times.len())),
        None,
    )
}

/// Builds the clean-room 19-row Clausius-Clapeyron `pressure` `data.frame`.
///
/// # Returns
/// `data.frame` (`temperature`, `pressure`).
fn build_pressure_fixture() -> RVal {
    let mut temp = Vec::with_capacity(19);
    let mut pres = Vec::with_capacity(19);
    for idx in 0_u32..19_u32 {
        let tc = f64::from(idx) * 20.0;
        let tk = tc + 273.15;
        let mm_hg = (20.386 - 5132.0 / tk).exp();
        temp.push(tc);
        pres.push((mm_hg * 10_000.0).round() / 10_000.0);
    }
    build_data_frame_rval(
        vec![make_dbl_col(&temp), make_dbl_col(&pres)],
        vec!["temperature".to_owned(), "pressure".to_owned()],
        &RowNamesStorage::CompactAuto(RowCount::new(19)),
        None,
    )
}

/// Builds the clean-room 31-row cylindrical tree allometry `trees` `data.frame`.
///
/// # Returns
/// `data.frame` (`Girth`, `Height`, `Volume`).
fn build_trees_fixture() -> RVal {
    let mut girth = Vec::with_capacity(31);
    let mut height = Vec::with_capacity(31);
    let mut volume = Vec::with_capacity(31);
    for idx in 0_u32..31_u32 {
        let k = f64::from(idx);
        let g = fast_contract_fma_f64(k, 0.38, 8.4);
        let h = 64.0 + (k * 0.65).floor();
        let vol = ((0.0021 * g * g * h) * 10.0).round() / 10.0;
        girth.push(g);
        height.push(h);
        volume.push(vol);
    }
    build_data_frame_rval(
        vec![
            make_dbl_col(&girth),
            make_dbl_col(&height),
            make_dbl_col(&volume),
        ],
        vec!["Girth".to_owned(), "Height".to_owned(), "Volume".to_owned()],
        &RowNamesStorage::CompactAuto(RowCount::new(31)),
        None,
    )
}

/// Builds the clean-room 40-row bimodal `faithful` eruption/waiting `data.frame`.
///
/// # Returns
/// `data.frame` (`eruptions`, `waiting`).
fn build_faithful_fixture() -> RVal {
    let mut erup = Vec::with_capacity(40);
    let mut wait = Vec::with_capacity(40);
    for idx in 0_u32..40_u32 {
        let k = f64::from(idx);
        let long_mode = idx.checked_rem(2) == Some(1);
        let e = if long_mode {
            fast_contract_fma_f64((k * 0.5).sin(), 0.35, 4.25)
        } else {
            fast_contract_fma_f64((k * 0.5).cos(), 0.25, 1.95)
        };
        let w = fast_contract_fma_f64(e, 10.8, 34.0).round();
        erup.push((e * 1000.0).round() / 1000.0);
        wait.push(w);
    }
    build_data_frame_rval(
        vec![make_dbl_col(&erup), make_dbl_col(&wait)],
        vec!["eruptions".to_owned(), "waiting".to_owned()],
        &RowNamesStorage::CompactAuto(RowCount::new(40)),
        None,
    )
}
