# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# RUN: %rook_fc1 --emit-ast %s
# Domain 02.6: Complex LHS & RHS replacement targets and quoted call targets.

names(x)[1L] <- "a"
attr(x, "k")$m[[2L]] <- 10L
"names<-"(x, "a")
a::b$c[[d]] <- e
99L -> levels(df$col)[1L]
dt[, c("a", "b") := list(1L, 2L)]

# CHECK: (program
# CHECK-NEXT: (assign <- (subset1 (call (sym "names") (arg _ (sym "x"))) (arg _ (int 1L))) (str "a"))
# CHECK-NEXT: (assign <- (subset2 (member $ (call (sym "attr") (arg _ (sym "x")) (arg _ (str "k"))) id:"m") (arg _ (int 2L))) (int 10L))
# CHECK-NEXT: (call (str "names<-") (arg _ (sym "x")) (arg _ (str "a")))
# CHECK-NEXT: (assign <- (subset2 (member $ (ns :: id:"a" id:"b") id:"c") (arg _ (sym "d"))) (sym "e"))
# CHECK-NEXT: (assign -> (int 99L) (subset1 (call (sym "levels") (arg _ (member $ (sym "df") id:"col"))) (arg _ (int 1L))))
# CHECK-NEXT: (subset1 (sym "dt") (arg _ missing) (arg _ (assign := (call (sym "c") (arg _ (str "a")) (arg _ (str "b"))) (call (sym "list") (arg _ (int 1L)) (arg _ (int 2L))))))
# CHECK-NEXT: )
