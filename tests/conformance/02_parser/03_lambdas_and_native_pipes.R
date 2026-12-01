# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# RUN: %rook_fc1 --emit-ast %s
# Domain 02.5: R 4.1+ shorthand lambdas (\(x) ...) and native pipes (|> with _ placeholder).

add <- \(x, y = 1L) x + y
variadic <- function(a, ... = 2L, ..1 = 3L) list(a, ..., ..1)
x |> f(1L, a = _) |> g("k" = _)
1L:3L |> {\(v) sum(v)}()

# CHECK: (program
# CHECK-NEXT: (assign <- (sym "add") (lambda (params "x" ("y" (int 1L))) (binary + (sym "x") (sym "y"))))
# CHECK-NEXT: (assign <- (sym "variadic") (function (params "a" ("..." (int 2L)) ("..1" (int 3L))) (call (sym "list") (arg _ (sym "a")) (arg _ ellipsis) (arg _ (dotdot 1)))))
# CHECK-NEXT: (pipe |> (pipe |> (sym "x") (call (sym "f") (arg _ (int 1L)) (arg id:"a" placeholder))) (call (sym "g") (arg str:"k" placeholder)))
# CHECK-NEXT: (pipe |> (binary : (int 1L) (int 3L)) (call (block (lambda (params "v") (call (sym "sum") (arg _ (sym "v")))))))
# CHECK-NEXT: )
