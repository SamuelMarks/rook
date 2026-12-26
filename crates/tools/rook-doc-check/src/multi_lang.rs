// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Backwards-compatible re-export facade for multi-language doc verifiers (`rook-doc-check::multi_lang`).

pub use crate::c_r_rd_ast::{check_c_header_file, check_r_stdlib_file, check_rd_file};
pub use crate::fs_port::{
    C_HEADER_SPDX_HEADER, HASH_SPDX_HEADER as R_STDLIB_SPDX_HEADER, RD_SPDX_HEADER,
    SLASH_SPDX_HEADER, WAT_SPDX_HEADER, strip_bom_and_require_spdx,
};
pub use crate::jsts_ast::{check_jsts_file, collect_jsdoc_block};
pub use crate::python_ast::check_python_file;
pub use crate::shell_ast::check_shell_file;
pub use crate::wit_wat_ast::{check_wat_file, check_wit_file};
