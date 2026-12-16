# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Domain 16: COW data.frame, Compact row.names, Subsetting, Grouping, Hash/Radix Merge Joins, and Binned Intervals.
# RUN: %rook check --strict-r46 %s && %rook run %s

# 1. Compact `row.names` (`c(NA_integer_, -n)`), `[`, `[[`, `$`, and `[<-` COW isolation
df <- data.frame(id = c(1L, 2L, 3L, 4L), grp = c("A", "B", "A", "B"), val = c(10.0, 20.0, 30.0, 40.0))
df_copy <- df
df[2L, "val"] <- 25.0
df$extra <- df$id * 2L
print(
  .row_names_info(df_copy, type = 1L) == -4L &&
    df_copy[[3L]][2L] == 20.0 &&
    df$val[2L] == 25.0 &&
    identical(df$extra, c(2L, 4L, 6L, 8L))
)
# CHECK: [1] TRUE

# 2. `split`, `tapply`, `aggregate`, and `table`
sp <- split(df_copy$val, df_copy$grp)
tap <- tapply(df_copy$val, df_copy$grp, sum)
agg <- aggregate(val ~ grp, data = df_copy, FUN = mean)
tbl <- table(df_copy$grp)
print(
  identical(sp$A, c(10.0, 30.0)) &&
    identical(as.double(tap), c(40.0, 60.0)) &&
    nrow(agg) == 2L &&
    identical(as.integer(tbl), c(2L, 2L))
)
# CHECK-NEXT: [1] TRUE

# 3. Inner, left, right, and full outer `merge` joins + `cut` / `findInterval`
lhs <- data.frame(k = c(1L, 2L, 3L), x = c("p", "q", "r"))
rhs <- data.frame(k = c(2L, 3L, 4L), y = c(200L, 300L, 400L))
m_in <- merge(lhs, rhs, by = "k")
m_left <- merge(lhs, rhs, by = "k", all.x = TRUE)
m_full <- merge(lhs, rhs, by = "k", all = TRUE)
bins <- findInterval(c(-1.0, 0.0, 5.0, 10.0), c(0.0, 5.0, 10.0))
cut_fac <- cut(c(1.0, 6.0, 9.0), breaks = c(0.0, 5.0, 10.0))
print(
  nrow(m_in) == 2L &&
    nrow(m_left) == 3L &&
    nrow(m_full) == 4L &&
    identical(bins, c(0L, 1L, 2L, 3L)) &&
    is.factor(cut_fac) &&
    length(levels(cut_fac)) == 2L
)
# CHECK-NEXT: [1] TRUE
