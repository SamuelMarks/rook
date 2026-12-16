# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Clean-room Room-1 Behavioral Specification Card for Zero-Copy C23/C++/Fortran FFI and DynLibPort.

id = DOM22-FFI-001
domain = 22
title = Zero-copy rook_ext.h borrow/COW pointers, scoped handle cleanup, closure callbacks without longjmp, and DynLibPort
contract = Foreign C23/C++/Fortran extensions interact through generational FfiHandleId handles and borrow-vs-COW slices without setjmp/longjmp across frames; external pointers run registered finalizers; and DynLibPort tracks loaded shared objects deterministically.

case = dll_registry_list | is.list(getLoadedDLLs()) => [1] TRUE
case = is_loaded_query | identical(is.loaded("nonexistent_c_symbol_xyz"), FALSE) => [1] TRUE
