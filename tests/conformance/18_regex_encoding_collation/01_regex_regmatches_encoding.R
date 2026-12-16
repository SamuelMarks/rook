# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Domain 18: Fixed/POSIX-ERE/PCRE perl=TRUE Regex, regmatches, EncodingTag, iconv, and Collation.
# RUN: %rook check --strict-r46 %s && %rook run %s

# 1. `fixed = TRUE`, `PosixExtended`, and `perl = TRUE` capture backreferences & lookaround
txt <- c("foo.bar", "fooXbar", "dup-dup", "abc-def")
m_fixed <- grepl("foo.bar", txt, fixed = TRUE)
m_ere <- grepl("foo.bar", txt)
swapped <- sub("^([a-z]+)-([a-z]+)$", "\\2:\\1", "left-right", perl = TRUE)
lookahead <- grepl("^[a-z]+(?=-dup$)", txt, perl = TRUE)
print(
  identical(m_fixed, c(TRUE, FALSE, FALSE, FALSE)) &&
    identical(m_ere, c(TRUE, TRUE, FALSE, FALSE)) &&
    identical(swapped, "right:left") &&
    identical(lookahead, c(FALSE, FALSE, TRUE, FALSE))
)
# CHECK: [1] TRUE

# 2. `regexpr` / `gregexpr` / `regmatches` extraction and replacement
src <- "items: #12, #345, #6"
hits <- gregexpr("#([0-9]+)", src, perl = TRUE)
extracted <- regmatches(src, hits)[[1L]]
edited <- src
regmatches(edited, hits) <- list(c("A", "B", "C"))
print(
  identical(extracted, c("#12", "#345", "#6")) &&
    identical(edited, "items: A, B, C")
)
# CHECK-NEXT: [1] TRUE

# 3. `EncodingTag`, `iconv`, and deterministic collation sorting
u8 <- enc2utf8("Z\u00fcrich")
lat1 <- iconv(u8, from = "UTF-8", to = "latin1")
back_u8 <- iconv(lat1, from = "latin1", to = "UTF-8")
sorted_words <- sort(c("banana", "apple", "cherry"))
print(
  identical(Encoding(u8), "UTF-8") &&
    identical(Encoding(lat1), "latin1") &&
    identical(back_u8, u8) &&
    identical(sorted_words, c("apple", "banana", "cherry"))
)
# CHECK-NEXT: [1] TRUE
