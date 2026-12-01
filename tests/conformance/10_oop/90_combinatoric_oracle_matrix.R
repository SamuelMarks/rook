# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Domain 10 Combinatoric S3, Group/Internal Generics & S4 Matrix
# RUN: %rook run %s

score <- function(x, mult = 1L) UseMethod("score")
score.tier2 <- function(x, mult = 1L) NextMethod("score") + 100L * mult
score.tier1 <- function(x, mult = 1L) unclass(x) * mult + 10L
score.default <- function(x, mult = 1L) unclass(x) * mult
Ops.modbox <- function(e1, e2) structure((unclass(e1) + unclass(e2)) %% 97L, class = "modbox")
length.modbox <- function(x) 777L
setClass("Vec2S4", slots = c(u = "numeric", v = "numeric"))
setGeneric("norm1_s4", function(obj, scale) standardGeneric("norm1_s4"))
setMethod("norm1_s4", signature(obj = "Vec2S4", scale = "numeric"), function(obj, scale) (abs(obj@u) + abs(obj@v)) * scale)

print(suppressWarnings(score(structure(-40L, class = c("tier2", "tier1")), 1L)))
# CHECK: [1] 70
print(suppressWarnings(score(structure(-40L, class = "tier1"), 1L)))
# CHECK-NEXT: [1] -30
print(suppressWarnings(score(-40L, 1L)))
# CHECK-NEXT: [1] -40
print(suppressWarnings(unclass(structure(-40L, class = "modbox") + structure(9L, class = "modbox"))))
# CHECK-NEXT: [1] 66
print(suppressWarnings(score(structure(-40L, class = c("tier2", "tier1")), 2L)))
# CHECK-NEXT: [1] 130
print(suppressWarnings(score(structure(-40L, class = "tier1"), 2L)))
# CHECK-NEXT: [1] -70
print(suppressWarnings(score(-40L, 2L)))
# CHECK-NEXT: [1] -80
print(suppressWarnings(unclass(structure(-40L, class = "modbox") + structure(18L, class = "modbox"))))
# CHECK-NEXT: [1] 75
print(suppressWarnings(score(structure(-40L, class = c("tier2", "tier1")), 3L)))
# CHECK-NEXT: [1] 190
print(suppressWarnings(score(structure(-40L, class = "tier1"), 3L)))
# CHECK-NEXT: [1] -110
print(suppressWarnings(score(-40L, 3L)))
# CHECK-NEXT: [1] -120
print(suppressWarnings(unclass(structure(-40L, class = "modbox") + structure(27L, class = "modbox"))))
# CHECK-NEXT: [1] 84
print(suppressWarnings(score(structure(-40L, class = c("tier2", "tier1")), -1L)))
# CHECK-NEXT: [1] -50
print(suppressWarnings(score(structure(-40L, class = "tier1"), -1L)))
# CHECK-NEXT: [1] 50
print(suppressWarnings(score(-40L, -1L)))
# CHECK-NEXT: [1] 40
print(suppressWarnings(unclass(structure(-40L, class = "modbox") + structure(-9L, class = "modbox"))))
# CHECK-NEXT: [1] 48
print(suppressWarnings(score(structure(-39L, class = c("tier2", "tier1")), 1L)))
# CHECK-NEXT: [1] 71
print(suppressWarnings(score(structure(-39L, class = "tier1"), 1L)))
# CHECK-NEXT: [1] -29
print(suppressWarnings(score(-39L, 1L)))
# CHECK-NEXT: [1] -39
print(suppressWarnings(unclass(structure(-39L, class = "modbox") + structure(9L, class = "modbox"))))
# CHECK-NEXT: [1] 67
print(suppressWarnings(score(structure(-39L, class = c("tier2", "tier1")), 2L)))
# CHECK-NEXT: [1] 132
print(suppressWarnings(score(structure(-39L, class = "tier1"), 2L)))
# CHECK-NEXT: [1] -68
print(suppressWarnings(score(-39L, 2L)))
# CHECK-NEXT: [1] -78
print(suppressWarnings(unclass(structure(-39L, class = "modbox") + structure(18L, class = "modbox"))))
# CHECK-NEXT: [1] 76
print(suppressWarnings(score(structure(-39L, class = c("tier2", "tier1")), 3L)))
# CHECK-NEXT: [1] 193
print(suppressWarnings(score(structure(-39L, class = "tier1"), 3L)))
# CHECK-NEXT: [1] -107
print(suppressWarnings(score(-39L, 3L)))
# CHECK-NEXT: [1] -117
print(suppressWarnings(unclass(structure(-39L, class = "modbox") + structure(27L, class = "modbox"))))
# CHECK-NEXT: [1] 85
print(suppressWarnings(score(structure(-39L, class = c("tier2", "tier1")), -1L)))
# CHECK-NEXT: [1] -51
print(suppressWarnings(score(structure(-39L, class = "tier1"), -1L)))
# CHECK-NEXT: [1] 49
print(suppressWarnings(score(-39L, -1L)))
# CHECK-NEXT: [1] 39
print(suppressWarnings(unclass(structure(-39L, class = "modbox") + structure(-9L, class = "modbox"))))
# CHECK-NEXT: [1] 49
print(suppressWarnings(score(structure(-38L, class = c("tier2", "tier1")), 1L)))
# CHECK-NEXT: [1] 72
print(suppressWarnings(score(structure(-38L, class = "tier1"), 1L)))
# CHECK-NEXT: [1] -28
print(suppressWarnings(score(-38L, 1L)))
# CHECK-NEXT: [1] -38
print(suppressWarnings(unclass(structure(-38L, class = "modbox") + structure(9L, class = "modbox"))))
# CHECK-NEXT: [1] 68
print(suppressWarnings(score(structure(-38L, class = c("tier2", "tier1")), 2L)))
# CHECK-NEXT: [1] 134
print(suppressWarnings(score(structure(-38L, class = "tier1"), 2L)))
# CHECK-NEXT: [1] -66
print(suppressWarnings(score(-38L, 2L)))
# CHECK-NEXT: [1] -76
print(suppressWarnings(unclass(structure(-38L, class = "modbox") + structure(18L, class = "modbox"))))
# CHECK-NEXT: [1] 77
print(suppressWarnings(score(structure(-38L, class = c("tier2", "tier1")), 3L)))
# CHECK-NEXT: [1] 196
print(suppressWarnings(score(structure(-38L, class = "tier1"), 3L)))
# CHECK-NEXT: [1] -104
print(suppressWarnings(score(-38L, 3L)))
# CHECK-NEXT: [1] -114
print(suppressWarnings(unclass(structure(-38L, class = "modbox") + structure(27L, class = "modbox"))))
# CHECK-NEXT: [1] 86
print(suppressWarnings(score(structure(-38L, class = c("tier2", "tier1")), -1L)))
# CHECK-NEXT: [1] -52
print(suppressWarnings(score(structure(-38L, class = "tier1"), -1L)))
# CHECK-NEXT: [1] 48
print(suppressWarnings(score(-38L, -1L)))
# CHECK-NEXT: [1] 38
print(suppressWarnings(unclass(structure(-38L, class = "modbox") + structure(-9L, class = "modbox"))))
# CHECK-NEXT: [1] 50
print(suppressWarnings(score(structure(-37L, class = c("tier2", "tier1")), 1L)))
# CHECK-NEXT: [1] 73
print(suppressWarnings(score(structure(-37L, class = "tier1"), 1L)))
# CHECK-NEXT: [1] -27
print(suppressWarnings(score(-37L, 1L)))
# CHECK-NEXT: [1] -37
print(suppressWarnings(unclass(structure(-37L, class = "modbox") + structure(9L, class = "modbox"))))
# CHECK-NEXT: [1] 69
print(suppressWarnings(score(structure(-37L, class = c("tier2", "tier1")), 2L)))
# CHECK-NEXT: [1] 136
print(suppressWarnings(score(structure(-37L, class = "tier1"), 2L)))
# CHECK-NEXT: [1] -64
print(suppressWarnings(score(-37L, 2L)))
# CHECK-NEXT: [1] -74
print(suppressWarnings(unclass(structure(-37L, class = "modbox") + structure(18L, class = "modbox"))))
# CHECK-NEXT: [1] 78
print(suppressWarnings(score(structure(-37L, class = c("tier2", "tier1")), 3L)))
# CHECK-NEXT: [1] 199
print(suppressWarnings(score(structure(-37L, class = "tier1"), 3L)))
# CHECK-NEXT: [1] -101
print(suppressWarnings(score(-37L, 3L)))
# CHECK-NEXT: [1] -111
print(suppressWarnings(unclass(structure(-37L, class = "modbox") + structure(27L, class = "modbox"))))
# CHECK-NEXT: [1] 87
print(suppressWarnings(score(structure(-37L, class = c("tier2", "tier1")), -1L)))
# CHECK-NEXT: [1] -53
print(suppressWarnings(score(structure(-37L, class = "tier1"), -1L)))
# CHECK-NEXT: [1] 47
print(suppressWarnings(score(-37L, -1L)))
# CHECK-NEXT: [1] 37
print(suppressWarnings(unclass(structure(-37L, class = "modbox") + structure(-9L, class = "modbox"))))
# CHECK-NEXT: [1] 51
print(suppressWarnings(score(structure(-36L, class = c("tier2", "tier1")), 1L)))
# CHECK-NEXT: [1] 74
print(suppressWarnings(score(structure(-36L, class = "tier1"), 1L)))
# CHECK-NEXT: [1] -26
print(suppressWarnings(score(-36L, 1L)))
# CHECK-NEXT: [1] -36
print(suppressWarnings(unclass(structure(-36L, class = "modbox") + structure(9L, class = "modbox"))))
# CHECK-NEXT: [1] 70
print(suppressWarnings(score(structure(-36L, class = c("tier2", "tier1")), 2L)))
# CHECK-NEXT: [1] 138
print(suppressWarnings(score(structure(-36L, class = "tier1"), 2L)))
# CHECK-NEXT: [1] -62
print(suppressWarnings(score(-36L, 2L)))
# CHECK-NEXT: [1] -72
print(suppressWarnings(unclass(structure(-36L, class = "modbox") + structure(18L, class = "modbox"))))
# CHECK-NEXT: [1] 79
print(suppressWarnings(score(structure(-36L, class = c("tier2", "tier1")), 3L)))
# CHECK-NEXT: [1] 202
print(suppressWarnings(score(structure(-36L, class = "tier1"), 3L)))
# CHECK-NEXT: [1] -98
print(suppressWarnings(score(-36L, 3L)))
# CHECK-NEXT: [1] -108
print(suppressWarnings(unclass(structure(-36L, class = "modbox") + structure(27L, class = "modbox"))))
# CHECK-NEXT: [1] 88
print(suppressWarnings(score(structure(-36L, class = c("tier2", "tier1")), -1L)))
# CHECK-NEXT: [1] -54
print(suppressWarnings(score(structure(-36L, class = "tier1"), -1L)))
# CHECK-NEXT: [1] 46
print(suppressWarnings(score(-36L, -1L)))
# CHECK-NEXT: [1] 36
print(suppressWarnings(unclass(structure(-36L, class = "modbox") + structure(-9L, class = "modbox"))))
# CHECK-NEXT: [1] 52
print(suppressWarnings(score(structure(-35L, class = c("tier2", "tier1")), 1L)))
# CHECK-NEXT: [1] 75
print(suppressWarnings(score(structure(-35L, class = "tier1"), 1L)))
# CHECK-NEXT: [1] -25
print(suppressWarnings(score(-35L, 1L)))
# CHECK-NEXT: [1] -35
print(suppressWarnings(unclass(structure(-35L, class = "modbox") + structure(9L, class = "modbox"))))
# CHECK-NEXT: [1] 71
print(suppressWarnings(score(structure(-35L, class = c("tier2", "tier1")), 2L)))
# CHECK-NEXT: [1] 140
print(suppressWarnings(score(structure(-35L, class = "tier1"), 2L)))
# CHECK-NEXT: [1] -60
print(suppressWarnings(score(-35L, 2L)))
# CHECK-NEXT: [1] -70
print(suppressWarnings(unclass(structure(-35L, class = "modbox") + structure(18L, class = "modbox"))))
# CHECK-NEXT: [1] 80
print(suppressWarnings(score(structure(-35L, class = c("tier2", "tier1")), 3L)))
# CHECK-NEXT: [1] 205
print(suppressWarnings(score(structure(-35L, class = "tier1"), 3L)))
# CHECK-NEXT: [1] -95
print(suppressWarnings(score(-35L, 3L)))
# CHECK-NEXT: [1] -105
print(suppressWarnings(unclass(structure(-35L, class = "modbox") + structure(27L, class = "modbox"))))
# CHECK-NEXT: [1] 89
print(suppressWarnings(score(structure(-35L, class = c("tier2", "tier1")), -1L)))
# CHECK-NEXT: [1] -55
print(suppressWarnings(score(structure(-35L, class = "tier1"), -1L)))
# CHECK-NEXT: [1] 45
print(suppressWarnings(score(-35L, -1L)))
# CHECK-NEXT: [1] 35
print(suppressWarnings(unclass(structure(-35L, class = "modbox") + structure(-9L, class = "modbox"))))
# CHECK-NEXT: [1] 53
print(suppressWarnings(score(structure(-34L, class = c("tier2", "tier1")), 1L)))
# CHECK-NEXT: [1] 76
print(suppressWarnings(score(structure(-34L, class = "tier1"), 1L)))
# CHECK-NEXT: [1] -24
print(suppressWarnings(score(-34L, 1L)))
# CHECK-NEXT: [1] -34
print(suppressWarnings(unclass(structure(-34L, class = "modbox") + structure(9L, class = "modbox"))))
# CHECK-NEXT: [1] 72
print(suppressWarnings(score(structure(-34L, class = c("tier2", "tier1")), 2L)))
# CHECK-NEXT: [1] 142
print(suppressWarnings(score(structure(-34L, class = "tier1"), 2L)))
# CHECK-NEXT: [1] -58
print(suppressWarnings(score(-34L, 2L)))
# CHECK-NEXT: [1] -68
print(suppressWarnings(unclass(structure(-34L, class = "modbox") + structure(18L, class = "modbox"))))
# CHECK-NEXT: [1] 81
print(suppressWarnings(score(structure(-34L, class = c("tier2", "tier1")), 3L)))
# CHECK-NEXT: [1] 208
print(suppressWarnings(score(structure(-34L, class = "tier1"), 3L)))
# CHECK-NEXT: [1] -92
print(suppressWarnings(score(-34L, 3L)))
# CHECK-NEXT: [1] -102
print(suppressWarnings(unclass(structure(-34L, class = "modbox") + structure(27L, class = "modbox"))))
# CHECK-NEXT: [1] 90
print(suppressWarnings(score(structure(-34L, class = c("tier2", "tier1")), -1L)))
# CHECK-NEXT: [1] -56
print(suppressWarnings(score(structure(-34L, class = "tier1"), -1L)))
# CHECK-NEXT: [1] 44
print(suppressWarnings(score(-34L, -1L)))
# CHECK-NEXT: [1] 34
print(suppressWarnings(unclass(structure(-34L, class = "modbox") + structure(-9L, class = "modbox"))))
# CHECK-NEXT: [1] 54
print(suppressWarnings(score(structure(-33L, class = c("tier2", "tier1")), 1L)))
# CHECK-NEXT: [1] 77
print(suppressWarnings(score(structure(-33L, class = "tier1"), 1L)))
# CHECK-NEXT: [1] -23
print(suppressWarnings(score(-33L, 1L)))
# CHECK-NEXT: [1] -33
print(suppressWarnings(unclass(structure(-33L, class = "modbox") + structure(9L, class = "modbox"))))
# CHECK-NEXT: [1] 73
print(suppressWarnings(score(structure(-33L, class = c("tier2", "tier1")), 2L)))
# CHECK-NEXT: [1] 144
print(suppressWarnings(score(structure(-33L, class = "tier1"), 2L)))
# CHECK-NEXT: [1] -56
print(suppressWarnings(score(-33L, 2L)))
# CHECK-NEXT: [1] -66
print(suppressWarnings(unclass(structure(-33L, class = "modbox") + structure(18L, class = "modbox"))))
# CHECK-NEXT: [1] 82
print(suppressWarnings(score(structure(-33L, class = c("tier2", "tier1")), 3L)))
# CHECK-NEXT: [1] 211
print(suppressWarnings(score(structure(-33L, class = "tier1"), 3L)))
# CHECK-NEXT: [1] -89
print(suppressWarnings(score(-33L, 3L)))
# CHECK-NEXT: [1] -99
print(suppressWarnings(unclass(structure(-33L, class = "modbox") + structure(27L, class = "modbox"))))
# CHECK-NEXT: [1] 91
print(suppressWarnings(score(structure(-33L, class = c("tier2", "tier1")), -1L)))
# CHECK-NEXT: [1] -57
print(suppressWarnings(score(structure(-33L, class = "tier1"), -1L)))
# CHECK-NEXT: [1] 43
print(suppressWarnings(score(-33L, -1L)))
# CHECK-NEXT: [1] 33
print(suppressWarnings(unclass(structure(-33L, class = "modbox") + structure(-9L, class = "modbox"))))
# CHECK-NEXT: [1] 55
print(suppressWarnings(score(structure(-32L, class = c("tier2", "tier1")), 1L)))
# CHECK-NEXT: [1] 78
print(suppressWarnings(score(structure(-32L, class = "tier1"), 1L)))
# CHECK-NEXT: [1] -22
print(suppressWarnings(score(-32L, 1L)))
# CHECK-NEXT: [1] -32
print(suppressWarnings(unclass(structure(-32L, class = "modbox") + structure(9L, class = "modbox"))))
# CHECK-NEXT: [1] 74
print(suppressWarnings(score(structure(-32L, class = c("tier2", "tier1")), 2L)))
# CHECK-NEXT: [1] 146
print(suppressWarnings(score(structure(-32L, class = "tier1"), 2L)))
# CHECK-NEXT: [1] -54
print(suppressWarnings(score(-32L, 2L)))
# CHECK-NEXT: [1] -64
print(suppressWarnings(unclass(structure(-32L, class = "modbox") + structure(18L, class = "modbox"))))
# CHECK-NEXT: [1] 83
print(suppressWarnings(score(structure(-32L, class = c("tier2", "tier1")), 3L)))
# CHECK-NEXT: [1] 214
print(suppressWarnings(score(structure(-32L, class = "tier1"), 3L)))
# CHECK-NEXT: [1] -86
print(suppressWarnings(score(-32L, 3L)))
# CHECK-NEXT: [1] -96
print(suppressWarnings(unclass(structure(-32L, class = "modbox") + structure(27L, class = "modbox"))))
# CHECK-NEXT: [1] 92
print(suppressWarnings(score(structure(-32L, class = c("tier2", "tier1")), -1L)))
# CHECK-NEXT: [1] -58
print(suppressWarnings(score(structure(-32L, class = "tier1"), -1L)))
# CHECK-NEXT: [1] 42
print(suppressWarnings(score(-32L, -1L)))
# CHECK-NEXT: [1] 32
print(suppressWarnings(unclass(structure(-32L, class = "modbox") + structure(-9L, class = "modbox"))))
# CHECK-NEXT: [1] 56
print(suppressWarnings(score(structure(-31L, class = c("tier2", "tier1")), 1L)))
# CHECK-NEXT: [1] 79
print(suppressWarnings(score(structure(-31L, class = "tier1"), 1L)))
# CHECK-NEXT: [1] -21
print(suppressWarnings(score(-31L, 1L)))
# CHECK-NEXT: [1] -31
print(suppressWarnings(unclass(structure(-31L, class = "modbox") + structure(9L, class = "modbox"))))
# CHECK-NEXT: [1] 75
print(suppressWarnings(score(structure(-31L, class = c("tier2", "tier1")), 2L)))
# CHECK-NEXT: [1] 148
print(suppressWarnings(score(structure(-31L, class = "tier1"), 2L)))
# CHECK-NEXT: [1] -52
print(suppressWarnings(score(-31L, 2L)))
# CHECK-NEXT: [1] -62
print(suppressWarnings(unclass(structure(-31L, class = "modbox") + structure(18L, class = "modbox"))))
# CHECK-NEXT: [1] 84
print(suppressWarnings(score(structure(-31L, class = c("tier2", "tier1")), 3L)))
# CHECK-NEXT: [1] 217
print(suppressWarnings(score(structure(-31L, class = "tier1"), 3L)))
# CHECK-NEXT: [1] -83
print(suppressWarnings(score(-31L, 3L)))
# CHECK-NEXT: [1] -93
print(suppressWarnings(unclass(structure(-31L, class = "modbox") + structure(27L, class = "modbox"))))
# CHECK-NEXT: [1] 93
print(suppressWarnings(score(structure(-31L, class = c("tier2", "tier1")), -1L)))
# CHECK-NEXT: [1] -59
print(suppressWarnings(score(structure(-31L, class = "tier1"), -1L)))
# CHECK-NEXT: [1] 41
print(suppressWarnings(score(-31L, -1L)))
# CHECK-NEXT: [1] 31
print(suppressWarnings(unclass(structure(-31L, class = "modbox") + structure(-9L, class = "modbox"))))
# CHECK-NEXT: [1] 57
print(suppressWarnings(score(structure(-30L, class = c("tier2", "tier1")), 1L)))
# CHECK-NEXT: [1] 80
print(suppressWarnings(score(structure(-30L, class = "tier1"), 1L)))
# CHECK-NEXT: [1] -20
print(suppressWarnings(score(-30L, 1L)))
# CHECK-NEXT: [1] -30
print(suppressWarnings(unclass(structure(-30L, class = "modbox") + structure(9L, class = "modbox"))))
# CHECK-NEXT: [1] 76
print(suppressWarnings(score(structure(-30L, class = c("tier2", "tier1")), 2L)))
# CHECK-NEXT: [1] 150
print(suppressWarnings(score(structure(-30L, class = "tier1"), 2L)))
# CHECK-NEXT: [1] -50
print(suppressWarnings(score(-30L, 2L)))
# CHECK-NEXT: [1] -60
print(suppressWarnings(unclass(structure(-30L, class = "modbox") + structure(18L, class = "modbox"))))
# CHECK-NEXT: [1] 85
print(suppressWarnings(score(structure(-30L, class = c("tier2", "tier1")), 3L)))
# CHECK-NEXT: [1] 220
print(suppressWarnings(score(structure(-30L, class = "tier1"), 3L)))
# CHECK-NEXT: [1] -80
print(suppressWarnings(score(-30L, 3L)))
# CHECK-NEXT: [1] -90
print(suppressWarnings(unclass(structure(-30L, class = "modbox") + structure(27L, class = "modbox"))))
# CHECK-NEXT: [1] 94
print(suppressWarnings(score(structure(-30L, class = c("tier2", "tier1")), -1L)))
# CHECK-NEXT: [1] -60
print(suppressWarnings(score(structure(-30L, class = "tier1"), -1L)))
# CHECK-NEXT: [1] 40
print(suppressWarnings(score(-30L, -1L)))
# CHECK-NEXT: [1] 30
print(suppressWarnings(unclass(structure(-30L, class = "modbox") + structure(-9L, class = "modbox"))))
# CHECK-NEXT: [1] 58
print(suppressWarnings(score(structure(-29L, class = c("tier2", "tier1")), 1L)))
# CHECK-NEXT: [1] 81
print(suppressWarnings(score(structure(-29L, class = "tier1"), 1L)))
# CHECK-NEXT: [1] -19
print(suppressWarnings(score(-29L, 1L)))
# CHECK-NEXT: [1] -29
print(suppressWarnings(unclass(structure(-29L, class = "modbox") + structure(9L, class = "modbox"))))
# CHECK-NEXT: [1] 77
print(suppressWarnings(score(structure(-29L, class = c("tier2", "tier1")), 2L)))
# CHECK-NEXT: [1] 152
print(suppressWarnings(score(structure(-29L, class = "tier1"), 2L)))
# CHECK-NEXT: [1] -48
print(suppressWarnings(score(-29L, 2L)))
# CHECK-NEXT: [1] -58
print(suppressWarnings(unclass(structure(-29L, class = "modbox") + structure(18L, class = "modbox"))))
# CHECK-NEXT: [1] 86
print(suppressWarnings(score(structure(-29L, class = c("tier2", "tier1")), 3L)))
# CHECK-NEXT: [1] 223
print(suppressWarnings(score(structure(-29L, class = "tier1"), 3L)))
# CHECK-NEXT: [1] -77
print(suppressWarnings(score(-29L, 3L)))
# CHECK-NEXT: [1] -87
print(suppressWarnings(unclass(structure(-29L, class = "modbox") + structure(27L, class = "modbox"))))
# CHECK-NEXT: [1] 95
print(suppressWarnings(score(structure(-29L, class = c("tier2", "tier1")), -1L)))
# CHECK-NEXT: [1] -61
print(suppressWarnings(score(structure(-29L, class = "tier1"), -1L)))
# CHECK-NEXT: [1] 39
print(suppressWarnings(score(-29L, -1L)))
# CHECK-NEXT: [1] 29
print(suppressWarnings(unclass(structure(-29L, class = "modbox") + structure(-9L, class = "modbox"))))
# CHECK-NEXT: [1] 59
print(suppressWarnings(score(structure(-28L, class = c("tier2", "tier1")), 1L)))
# CHECK-NEXT: [1] 82
print(suppressWarnings(score(structure(-28L, class = "tier1"), 1L)))
# CHECK-NEXT: [1] -18
print(suppressWarnings(score(-28L, 1L)))
# CHECK-NEXT: [1] -28
print(suppressWarnings(unclass(structure(-28L, class = "modbox") + structure(9L, class = "modbox"))))
# CHECK-NEXT: [1] 78
print(suppressWarnings(score(structure(-28L, class = c("tier2", "tier1")), 2L)))
# CHECK-NEXT: [1] 154
print(suppressWarnings(score(structure(-28L, class = "tier1"), 2L)))
# CHECK-NEXT: [1] -46
print(suppressWarnings(score(-28L, 2L)))
# CHECK-NEXT: [1] -56
print(suppressWarnings(unclass(structure(-28L, class = "modbox") + structure(18L, class = "modbox"))))
# CHECK-NEXT: [1] 87
print(suppressWarnings(score(structure(-28L, class = c("tier2", "tier1")), 3L)))
# CHECK-NEXT: [1] 226
print(suppressWarnings(score(structure(-28L, class = "tier1"), 3L)))
# CHECK-NEXT: [1] -74
print(suppressWarnings(score(-28L, 3L)))
# CHECK-NEXT: [1] -84
print(suppressWarnings(unclass(structure(-28L, class = "modbox") + structure(27L, class = "modbox"))))
# CHECK-NEXT: [1] 96
print(suppressWarnings(score(structure(-28L, class = c("tier2", "tier1")), -1L)))
# CHECK-NEXT: [1] -62
print(suppressWarnings(score(structure(-28L, class = "tier1"), -1L)))
# CHECK-NEXT: [1] 38
print(suppressWarnings(score(-28L, -1L)))
# CHECK-NEXT: [1] 28
print(suppressWarnings(unclass(structure(-28L, class = "modbox") + structure(-9L, class = "modbox"))))
# CHECK-NEXT: [1] 60
print(suppressWarnings(score(structure(-27L, class = c("tier2", "tier1")), 1L)))
# CHECK-NEXT: [1] 83
print(suppressWarnings(score(structure(-27L, class = "tier1"), 1L)))
# CHECK-NEXT: [1] -17
print(suppressWarnings(score(-27L, 1L)))
# CHECK-NEXT: [1] -27
print(suppressWarnings(unclass(structure(-27L, class = "modbox") + structure(9L, class = "modbox"))))
# CHECK-NEXT: [1] 79
print(suppressWarnings(score(structure(-27L, class = c("tier2", "tier1")), 2L)))
# CHECK-NEXT: [1] 156
print(suppressWarnings(score(structure(-27L, class = "tier1"), 2L)))
# CHECK-NEXT: [1] -44
print(suppressWarnings(score(-27L, 2L)))
# CHECK-NEXT: [1] -54
print(suppressWarnings(unclass(structure(-27L, class = "modbox") + structure(18L, class = "modbox"))))
# CHECK-NEXT: [1] 88
print(suppressWarnings(score(structure(-27L, class = c("tier2", "tier1")), 3L)))
# CHECK-NEXT: [1] 229
print(suppressWarnings(score(structure(-27L, class = "tier1"), 3L)))
# CHECK-NEXT: [1] -71
print(suppressWarnings(score(-27L, 3L)))
# CHECK-NEXT: [1] -81
print(suppressWarnings(unclass(structure(-27L, class = "modbox") + structure(27L, class = "modbox"))))
# CHECK-NEXT: [1] 0
print(suppressWarnings(score(structure(-27L, class = c("tier2", "tier1")), -1L)))
# CHECK-NEXT: [1] -63
print(suppressWarnings(score(structure(-27L, class = "tier1"), -1L)))
# CHECK-NEXT: [1] 37
print(suppressWarnings(score(-27L, -1L)))
# CHECK-NEXT: [1] 27
print(suppressWarnings(unclass(structure(-27L, class = "modbox") + structure(-9L, class = "modbox"))))
# CHECK-NEXT: [1] 61
print(suppressWarnings(score(structure(-26L, class = c("tier2", "tier1")), 1L)))
# CHECK-NEXT: [1] 84
print(suppressWarnings(score(structure(-26L, class = "tier1"), 1L)))
# CHECK-NEXT: [1] -16
print(suppressWarnings(score(-26L, 1L)))
# CHECK-NEXT: [1] -26
print(suppressWarnings(unclass(structure(-26L, class = "modbox") + structure(9L, class = "modbox"))))
# CHECK-NEXT: [1] 80
print(suppressWarnings(score(structure(-26L, class = c("tier2", "tier1")), 2L)))
# CHECK-NEXT: [1] 158
print(suppressWarnings(score(structure(-26L, class = "tier1"), 2L)))
# CHECK-NEXT: [1] -42
print(suppressWarnings(score(-26L, 2L)))
# CHECK-NEXT: [1] -52
print(suppressWarnings(unclass(structure(-26L, class = "modbox") + structure(18L, class = "modbox"))))
# CHECK-NEXT: [1] 89
print(suppressWarnings(score(structure(-26L, class = c("tier2", "tier1")), 3L)))
# CHECK-NEXT: [1] 232
print(suppressWarnings(score(structure(-26L, class = "tier1"), 3L)))
# CHECK-NEXT: [1] -68
print(suppressWarnings(score(-26L, 3L)))
# CHECK-NEXT: [1] -78
print(suppressWarnings(unclass(structure(-26L, class = "modbox") + structure(27L, class = "modbox"))))
# CHECK-NEXT: [1] 1
print(suppressWarnings(score(structure(-26L, class = c("tier2", "tier1")), -1L)))
# CHECK-NEXT: [1] -64
print(suppressWarnings(score(structure(-26L, class = "tier1"), -1L)))
# CHECK-NEXT: [1] 36
print(suppressWarnings(score(-26L, -1L)))
# CHECK-NEXT: [1] 26
print(suppressWarnings(unclass(structure(-26L, class = "modbox") + structure(-9L, class = "modbox"))))
# CHECK-NEXT: [1] 62
print(suppressWarnings(score(structure(-25L, class = c("tier2", "tier1")), 1L)))
# CHECK-NEXT: [1] 85
print(suppressWarnings(score(structure(-25L, class = "tier1"), 1L)))
# CHECK-NEXT: [1] -15
print(suppressWarnings(score(-25L, 1L)))
# CHECK-NEXT: [1] -25
print(suppressWarnings(unclass(structure(-25L, class = "modbox") + structure(9L, class = "modbox"))))
# CHECK-NEXT: [1] 81
print(suppressWarnings(score(structure(-25L, class = c("tier2", "tier1")), 2L)))
# CHECK-NEXT: [1] 160
print(suppressWarnings(score(structure(-25L, class = "tier1"), 2L)))
# CHECK-NEXT: [1] -40
print(suppressWarnings(score(-25L, 2L)))
# CHECK-NEXT: [1] -50
print(suppressWarnings(unclass(structure(-25L, class = "modbox") + structure(18L, class = "modbox"))))
# CHECK-NEXT: [1] 90
print(suppressWarnings(score(structure(-25L, class = c("tier2", "tier1")), 3L)))
# CHECK-NEXT: [1] 235
print(suppressWarnings(score(structure(-25L, class = "tier1"), 3L)))
# CHECK-NEXT: [1] -65
print(suppressWarnings(score(-25L, 3L)))
# CHECK-NEXT: [1] -75
print(suppressWarnings(unclass(structure(-25L, class = "modbox") + structure(27L, class = "modbox"))))
# CHECK-NEXT: [1] 2
print(suppressWarnings(score(structure(-25L, class = c("tier2", "tier1")), -1L)))
# CHECK-NEXT: [1] -65
print(suppressWarnings(score(structure(-25L, class = "tier1"), -1L)))
# CHECK-NEXT: [1] 35
print(suppressWarnings(score(-25L, -1L)))
# CHECK-NEXT: [1] 25
print(suppressWarnings(unclass(structure(-25L, class = "modbox") + structure(-9L, class = "modbox"))))
# CHECK-NEXT: [1] 63
print(suppressWarnings(score(structure(-24L, class = c("tier2", "tier1")), 1L)))
# CHECK-NEXT: [1] 86
print(suppressWarnings(score(structure(-24L, class = "tier1"), 1L)))
# CHECK-NEXT: [1] -14
print(suppressWarnings(score(-24L, 1L)))
# CHECK-NEXT: [1] -24
print(suppressWarnings(unclass(structure(-24L, class = "modbox") + structure(9L, class = "modbox"))))
# CHECK-NEXT: [1] 82
print(suppressWarnings(score(structure(-24L, class = c("tier2", "tier1")), 2L)))
# CHECK-NEXT: [1] 162
print(suppressWarnings(score(structure(-24L, class = "tier1"), 2L)))
# CHECK-NEXT: [1] -38
print(suppressWarnings(score(-24L, 2L)))
# CHECK-NEXT: [1] -48
print(suppressWarnings(unclass(structure(-24L, class = "modbox") + structure(18L, class = "modbox"))))
# CHECK-NEXT: [1] 91
print(suppressWarnings(score(structure(-24L, class = c("tier2", "tier1")), 3L)))
# CHECK-NEXT: [1] 238
print(suppressWarnings(score(structure(-24L, class = "tier1"), 3L)))
# CHECK-NEXT: [1] -62
print(suppressWarnings(score(-24L, 3L)))
# CHECK-NEXT: [1] -72
print(suppressWarnings(unclass(structure(-24L, class = "modbox") + structure(27L, class = "modbox"))))
# CHECK-NEXT: [1] 3
print(suppressWarnings(score(structure(-24L, class = c("tier2", "tier1")), -1L)))
# CHECK-NEXT: [1] -66
print(suppressWarnings(score(structure(-24L, class = "tier1"), -1L)))
# CHECK-NEXT: [1] 34
print(suppressWarnings(score(-24L, -1L)))
# CHECK-NEXT: [1] 24
print(suppressWarnings(unclass(structure(-24L, class = "modbox") + structure(-9L, class = "modbox"))))
# CHECK-NEXT: [1] 64
print(suppressWarnings(score(structure(-23L, class = c("tier2", "tier1")), 1L)))
# CHECK-NEXT: [1] 87
print(suppressWarnings(score(structure(-23L, class = "tier1"), 1L)))
# CHECK-NEXT: [1] -13
print(suppressWarnings(score(-23L, 1L)))
# CHECK-NEXT: [1] -23
print(suppressWarnings(unclass(structure(-23L, class = "modbox") + structure(9L, class = "modbox"))))
# CHECK-NEXT: [1] 83
print(suppressWarnings(score(structure(-23L, class = c("tier2", "tier1")), 2L)))
# CHECK-NEXT: [1] 164
print(suppressWarnings(score(structure(-23L, class = "tier1"), 2L)))
# CHECK-NEXT: [1] -36
print(suppressWarnings(score(-23L, 2L)))
# CHECK-NEXT: [1] -46
print(suppressWarnings(unclass(structure(-23L, class = "modbox") + structure(18L, class = "modbox"))))
# CHECK-NEXT: [1] 92
print(suppressWarnings(score(structure(-23L, class = c("tier2", "tier1")), 3L)))
# CHECK-NEXT: [1] 241
print(suppressWarnings(score(structure(-23L, class = "tier1"), 3L)))
# CHECK-NEXT: [1] -59
print(suppressWarnings(score(-23L, 3L)))
# CHECK-NEXT: [1] -69
print(suppressWarnings(unclass(structure(-23L, class = "modbox") + structure(27L, class = "modbox"))))
# CHECK-NEXT: [1] 4
print(suppressWarnings(score(structure(-23L, class = c("tier2", "tier1")), -1L)))
# CHECK-NEXT: [1] -67
print(suppressWarnings(score(structure(-23L, class = "tier1"), -1L)))
# CHECK-NEXT: [1] 33
print(suppressWarnings(score(-23L, -1L)))
# CHECK-NEXT: [1] 23
print(suppressWarnings(unclass(structure(-23L, class = "modbox") + structure(-9L, class = "modbox"))))
# CHECK-NEXT: [1] 65
print(suppressWarnings(score(structure(-22L, class = c("tier2", "tier1")), 1L)))
# CHECK-NEXT: [1] 88
print(suppressWarnings(score(structure(-22L, class = "tier1"), 1L)))
# CHECK-NEXT: [1] -12
print(suppressWarnings(score(-22L, 1L)))
# CHECK-NEXT: [1] -22
print(suppressWarnings(unclass(structure(-22L, class = "modbox") + structure(9L, class = "modbox"))))
# CHECK-NEXT: [1] 84
print(suppressWarnings(score(structure(-22L, class = c("tier2", "tier1")), 2L)))
# CHECK-NEXT: [1] 166
print(suppressWarnings(score(structure(-22L, class = "tier1"), 2L)))
# CHECK-NEXT: [1] -34
print(suppressWarnings(score(-22L, 2L)))
# CHECK-NEXT: [1] -44
print(suppressWarnings(unclass(structure(-22L, class = "modbox") + structure(18L, class = "modbox"))))
# CHECK-NEXT: [1] 93
print(suppressWarnings(score(structure(-22L, class = c("tier2", "tier1")), 3L)))
# CHECK-NEXT: [1] 244
print(suppressWarnings(score(structure(-22L, class = "tier1"), 3L)))
# CHECK-NEXT: [1] -56
print(suppressWarnings(score(-22L, 3L)))
# CHECK-NEXT: [1] -66
print(suppressWarnings(unclass(structure(-22L, class = "modbox") + structure(27L, class = "modbox"))))
# CHECK-NEXT: [1] 5
print(suppressWarnings(score(structure(-22L, class = c("tier2", "tier1")), -1L)))
# CHECK-NEXT: [1] -68
print(suppressWarnings(score(structure(-22L, class = "tier1"), -1L)))
# CHECK-NEXT: [1] 32
print(suppressWarnings(score(-22L, -1L)))
# CHECK-NEXT: [1] 22
print(suppressWarnings(unclass(structure(-22L, class = "modbox") + structure(-9L, class = "modbox"))))
# CHECK-NEXT: [1] 66
print(suppressWarnings(score(structure(-21L, class = c("tier2", "tier1")), 1L)))
# CHECK-NEXT: [1] 89
print(suppressWarnings(score(structure(-21L, class = "tier1"), 1L)))
# CHECK-NEXT: [1] -11
print(suppressWarnings(score(-21L, 1L)))
# CHECK-NEXT: [1] -21
print(suppressWarnings(unclass(structure(-21L, class = "modbox") + structure(9L, class = "modbox"))))
# CHECK-NEXT: [1] 85
print(suppressWarnings(score(structure(-21L, class = c("tier2", "tier1")), 2L)))
# CHECK-NEXT: [1] 168
print(suppressWarnings(score(structure(-21L, class = "tier1"), 2L)))
# CHECK-NEXT: [1] -32
print(suppressWarnings(score(-21L, 2L)))
# CHECK-NEXT: [1] -42
print(suppressWarnings(unclass(structure(-21L, class = "modbox") + structure(18L, class = "modbox"))))
# CHECK-NEXT: [1] 94
print(suppressWarnings(score(structure(-21L, class = c("tier2", "tier1")), 3L)))
# CHECK-NEXT: [1] 247
print(suppressWarnings(score(structure(-21L, class = "tier1"), 3L)))
# CHECK-NEXT: [1] -53
print(suppressWarnings(score(-21L, 3L)))
# CHECK-NEXT: [1] -63
print(suppressWarnings(unclass(structure(-21L, class = "modbox") + structure(27L, class = "modbox"))))
# CHECK-NEXT: [1] 6
print(suppressWarnings(score(structure(-21L, class = c("tier2", "tier1")), -1L)))
# CHECK-NEXT: [1] -69
print(suppressWarnings(score(structure(-21L, class = "tier1"), -1L)))
# CHECK-NEXT: [1] 31
print(suppressWarnings(score(-21L, -1L)))
# CHECK-NEXT: [1] 21
print(suppressWarnings(unclass(structure(-21L, class = "modbox") + structure(-9L, class = "modbox"))))
# CHECK-NEXT: [1] 67
print(suppressWarnings(score(structure(-20L, class = c("tier2", "tier1")), 1L)))
# CHECK-NEXT: [1] 90
print(suppressWarnings(score(structure(-20L, class = "tier1"), 1L)))
# CHECK-NEXT: [1] -10
print(suppressWarnings(score(-20L, 1L)))
# CHECK-NEXT: [1] -20
print(suppressWarnings(unclass(structure(-20L, class = "modbox") + structure(9L, class = "modbox"))))
# CHECK-NEXT: [1] 86
print(suppressWarnings(score(structure(-20L, class = c("tier2", "tier1")), 2L)))
# CHECK-NEXT: [1] 170
print(suppressWarnings(score(structure(-20L, class = "tier1"), 2L)))
# CHECK-NEXT: [1] -30
print(suppressWarnings(score(-20L, 2L)))
# CHECK-NEXT: [1] -40
print(suppressWarnings(unclass(structure(-20L, class = "modbox") + structure(18L, class = "modbox"))))
# CHECK-NEXT: [1] 95
print(suppressWarnings(score(structure(-20L, class = c("tier2", "tier1")), 3L)))
# CHECK-NEXT: [1] 250
print(suppressWarnings(score(structure(-20L, class = "tier1"), 3L)))
# CHECK-NEXT: [1] -50
print(suppressWarnings(score(-20L, 3L)))
# CHECK-NEXT: [1] -60
print(suppressWarnings(unclass(structure(-20L, class = "modbox") + structure(27L, class = "modbox"))))
# CHECK-NEXT: [1] 7
print(suppressWarnings(score(structure(-20L, class = c("tier2", "tier1")), -1L)))
# CHECK-NEXT: [1] -70
print(suppressWarnings(score(structure(-20L, class = "tier1"), -1L)))
# CHECK-NEXT: [1] 30
print(suppressWarnings(score(-20L, -1L)))
# CHECK-NEXT: [1] 20
print(suppressWarnings(unclass(structure(-20L, class = "modbox") + structure(-9L, class = "modbox"))))
# CHECK-NEXT: [1] 68
print(suppressWarnings(score(structure(-19L, class = c("tier2", "tier1")), 1L)))
# CHECK-NEXT: [1] 91
print(suppressWarnings(score(structure(-19L, class = "tier1"), 1L)))
# CHECK-NEXT: [1] -9
print(suppressWarnings(score(-19L, 1L)))
# CHECK-NEXT: [1] -19
print(suppressWarnings(unclass(structure(-19L, class = "modbox") + structure(9L, class = "modbox"))))
# CHECK-NEXT: [1] 87
print(suppressWarnings(score(structure(-19L, class = c("tier2", "tier1")), 2L)))
# CHECK-NEXT: [1] 172
print(suppressWarnings(score(structure(-19L, class = "tier1"), 2L)))
# CHECK-NEXT: [1] -28
print(suppressWarnings(score(-19L, 2L)))
# CHECK-NEXT: [1] -38
print(suppressWarnings(unclass(structure(-19L, class = "modbox") + structure(18L, class = "modbox"))))
# CHECK-NEXT: [1] 96
print(suppressWarnings(score(structure(-19L, class = c("tier2", "tier1")), 3L)))
# CHECK-NEXT: [1] 253
print(suppressWarnings(score(structure(-19L, class = "tier1"), 3L)))
# CHECK-NEXT: [1] -47
print(suppressWarnings(score(-19L, 3L)))
# CHECK-NEXT: [1] -57
print(suppressWarnings(unclass(structure(-19L, class = "modbox") + structure(27L, class = "modbox"))))
# CHECK-NEXT: [1] 8
print(suppressWarnings(score(structure(-19L, class = c("tier2", "tier1")), -1L)))
# CHECK-NEXT: [1] -71
print(suppressWarnings(score(structure(-19L, class = "tier1"), -1L)))
# CHECK-NEXT: [1] 29
print(suppressWarnings(score(-19L, -1L)))
# CHECK-NEXT: [1] 19
print(suppressWarnings(unclass(structure(-19L, class = "modbox") + structure(-9L, class = "modbox"))))
# CHECK-NEXT: [1] 69
print(suppressWarnings(score(structure(-18L, class = c("tier2", "tier1")), 1L)))
# CHECK-NEXT: [1] 92
print(suppressWarnings(score(structure(-18L, class = "tier1"), 1L)))
# CHECK-NEXT: [1] -8
print(suppressWarnings(score(-18L, 1L)))
# CHECK-NEXT: [1] -18
print(suppressWarnings(unclass(structure(-18L, class = "modbox") + structure(9L, class = "modbox"))))
# CHECK-NEXT: [1] 88
print(suppressWarnings(score(structure(-18L, class = c("tier2", "tier1")), 2L)))
# CHECK-NEXT: [1] 174
print(suppressWarnings(score(structure(-18L, class = "tier1"), 2L)))
# CHECK-NEXT: [1] -26
print(suppressWarnings(score(-18L, 2L)))
# CHECK-NEXT: [1] -36
print(suppressWarnings(unclass(structure(-18L, class = "modbox") + structure(18L, class = "modbox"))))
# CHECK-NEXT: [1] 0
print(suppressWarnings(score(structure(-18L, class = c("tier2", "tier1")), 3L)))
# CHECK-NEXT: [1] 256
print(suppressWarnings(score(structure(-18L, class = "tier1"), 3L)))
# CHECK-NEXT: [1] -44
print(suppressWarnings(score(-18L, 3L)))
# CHECK-NEXT: [1] -54
print(suppressWarnings(unclass(structure(-18L, class = "modbox") + structure(27L, class = "modbox"))))
# CHECK-NEXT: [1] 9
print(suppressWarnings(score(structure(-18L, class = c("tier2", "tier1")), -1L)))
# CHECK-NEXT: [1] -72
print(suppressWarnings(score(structure(-18L, class = "tier1"), -1L)))
# CHECK-NEXT: [1] 28
print(suppressWarnings(score(-18L, -1L)))
# CHECK-NEXT: [1] 18
print(suppressWarnings(unclass(structure(-18L, class = "modbox") + structure(-9L, class = "modbox"))))
# CHECK-NEXT: [1] 70
print(suppressWarnings(score(structure(-17L, class = c("tier2", "tier1")), 1L)))
# CHECK-NEXT: [1] 93
print(suppressWarnings(score(structure(-17L, class = "tier1"), 1L)))
# CHECK-NEXT: [1] -7
print(suppressWarnings(score(-17L, 1L)))
# CHECK-NEXT: [1] -17
print(suppressWarnings(unclass(structure(-17L, class = "modbox") + structure(9L, class = "modbox"))))
# CHECK-NEXT: [1] 89
print(suppressWarnings(score(structure(-17L, class = c("tier2", "tier1")), 2L)))
# CHECK-NEXT: [1] 176
print(suppressWarnings(score(structure(-17L, class = "tier1"), 2L)))
# CHECK-NEXT: [1] -24
print(suppressWarnings(score(-17L, 2L)))
# CHECK-NEXT: [1] -34
print(suppressWarnings(unclass(structure(-17L, class = "modbox") + structure(18L, class = "modbox"))))
# CHECK-NEXT: [1] 1
print(suppressWarnings(score(structure(-17L, class = c("tier2", "tier1")), 3L)))
# CHECK-NEXT: [1] 259
print(suppressWarnings(score(structure(-17L, class = "tier1"), 3L)))
# CHECK-NEXT: [1] -41
print(suppressWarnings(score(-17L, 3L)))
# CHECK-NEXT: [1] -51
print(suppressWarnings(unclass(structure(-17L, class = "modbox") + structure(27L, class = "modbox"))))
# CHECK-NEXT: [1] 10
print(suppressWarnings(score(structure(-17L, class = c("tier2", "tier1")), -1L)))
# CHECK-NEXT: [1] -73
print(suppressWarnings(score(structure(-17L, class = "tier1"), -1L)))
# CHECK-NEXT: [1] 27
print(suppressWarnings(score(-17L, -1L)))
# CHECK-NEXT: [1] 17
print(suppressWarnings(unclass(structure(-17L, class = "modbox") + structure(-9L, class = "modbox"))))
# CHECK-NEXT: [1] 71
print(suppressWarnings(score(structure(-16L, class = c("tier2", "tier1")), 1L)))
# CHECK-NEXT: [1] 94
print(suppressWarnings(score(structure(-16L, class = "tier1"), 1L)))
# CHECK-NEXT: [1] -6
print(suppressWarnings(score(-16L, 1L)))
# CHECK-NEXT: [1] -16
print(suppressWarnings(unclass(structure(-16L, class = "modbox") + structure(9L, class = "modbox"))))
# CHECK-NEXT: [1] 90
print(suppressWarnings(score(structure(-16L, class = c("tier2", "tier1")), 2L)))
# CHECK-NEXT: [1] 178
print(suppressWarnings(score(structure(-16L, class = "tier1"), 2L)))
# CHECK-NEXT: [1] -22
print(suppressWarnings(score(-16L, 2L)))
# CHECK-NEXT: [1] -32
print(suppressWarnings(unclass(structure(-16L, class = "modbox") + structure(18L, class = "modbox"))))
# CHECK-NEXT: [1] 2
print(suppressWarnings(score(structure(-16L, class = c("tier2", "tier1")), 3L)))
# CHECK-NEXT: [1] 262
print(suppressWarnings(score(structure(-16L, class = "tier1"), 3L)))
# CHECK-NEXT: [1] -38
print(suppressWarnings(score(-16L, 3L)))
# CHECK-NEXT: [1] -48
print(suppressWarnings(unclass(structure(-16L, class = "modbox") + structure(27L, class = "modbox"))))
# CHECK-NEXT: [1] 11
print(suppressWarnings(score(structure(-16L, class = c("tier2", "tier1")), -1L)))
# CHECK-NEXT: [1] -74
print(suppressWarnings(score(structure(-16L, class = "tier1"), -1L)))
# CHECK-NEXT: [1] 26
print(suppressWarnings(score(-16L, -1L)))
# CHECK-NEXT: [1] 16
print(suppressWarnings(unclass(structure(-16L, class = "modbox") + structure(-9L, class = "modbox"))))
# CHECK-NEXT: [1] 72
print(suppressWarnings(score(structure(-15L, class = c("tier2", "tier1")), 1L)))
# CHECK-NEXT: [1] 95
print(suppressWarnings(score(structure(-15L, class = "tier1"), 1L)))
# CHECK-NEXT: [1] -5
print(suppressWarnings(score(-15L, 1L)))
# CHECK-NEXT: [1] -15
print(suppressWarnings(unclass(structure(-15L, class = "modbox") + structure(9L, class = "modbox"))))
# CHECK-NEXT: [1] 91
print(suppressWarnings(score(structure(-15L, class = c("tier2", "tier1")), 2L)))
# CHECK-NEXT: [1] 180
print(suppressWarnings(score(structure(-15L, class = "tier1"), 2L)))
# CHECK-NEXT: [1] -20
print(suppressWarnings(score(-15L, 2L)))
# CHECK-NEXT: [1] -30
print(suppressWarnings(unclass(structure(-15L, class = "modbox") + structure(18L, class = "modbox"))))
# CHECK-NEXT: [1] 3
print(suppressWarnings(score(structure(-15L, class = c("tier2", "tier1")), 3L)))
# CHECK-NEXT: [1] 265
print(suppressWarnings(score(structure(-15L, class = "tier1"), 3L)))
# CHECK-NEXT: [1] -35
print(suppressWarnings(score(-15L, 3L)))
# CHECK-NEXT: [1] -45
print(suppressWarnings(unclass(structure(-15L, class = "modbox") + structure(27L, class = "modbox"))))
# CHECK-NEXT: [1] 12
print(suppressWarnings(score(structure(-15L, class = c("tier2", "tier1")), -1L)))
# CHECK-NEXT: [1] -75
print(suppressWarnings(score(structure(-15L, class = "tier1"), -1L)))
# CHECK-NEXT: [1] 25
print(suppressWarnings(score(-15L, -1L)))
# CHECK-NEXT: [1] 15
print(suppressWarnings(unclass(structure(-15L, class = "modbox") + structure(-9L, class = "modbox"))))
# CHECK-NEXT: [1] 73
print(suppressWarnings(score(structure(-14L, class = c("tier2", "tier1")), 1L)))
# CHECK-NEXT: [1] 96
print(suppressWarnings(score(structure(-14L, class = "tier1"), 1L)))
# CHECK-NEXT: [1] -4
print(suppressWarnings(score(-14L, 1L)))
# CHECK-NEXT: [1] -14
print(suppressWarnings(unclass(structure(-14L, class = "modbox") + structure(9L, class = "modbox"))))
# CHECK-NEXT: [1] 92
print(suppressWarnings(score(structure(-14L, class = c("tier2", "tier1")), 2L)))
# CHECK-NEXT: [1] 182
print(suppressWarnings(score(structure(-14L, class = "tier1"), 2L)))
# CHECK-NEXT: [1] -18
print(suppressWarnings(score(-14L, 2L)))
# CHECK-NEXT: [1] -28
print(suppressWarnings(unclass(structure(-14L, class = "modbox") + structure(18L, class = "modbox"))))
# CHECK-NEXT: [1] 4
print(suppressWarnings(score(structure(-14L, class = c("tier2", "tier1")), 3L)))
# CHECK-NEXT: [1] 268
print(suppressWarnings(score(structure(-14L, class = "tier1"), 3L)))
# CHECK-NEXT: [1] -32
print(suppressWarnings(score(-14L, 3L)))
# CHECK-NEXT: [1] -42
print(suppressWarnings(unclass(structure(-14L, class = "modbox") + structure(27L, class = "modbox"))))
# CHECK-NEXT: [1] 13
print(suppressWarnings(score(structure(-14L, class = c("tier2", "tier1")), -1L)))
# CHECK-NEXT: [1] -76
print(suppressWarnings(score(structure(-14L, class = "tier1"), -1L)))
# CHECK-NEXT: [1] 24
print(suppressWarnings(score(-14L, -1L)))
# CHECK-NEXT: [1] 14
print(suppressWarnings(unclass(structure(-14L, class = "modbox") + structure(-9L, class = "modbox"))))
# CHECK-NEXT: [1] 74
print(suppressWarnings(score(structure(-13L, class = c("tier2", "tier1")), 1L)))
# CHECK-NEXT: [1] 97
print(suppressWarnings(score(structure(-13L, class = "tier1"), 1L)))
# CHECK-NEXT: [1] -3
print(suppressWarnings(score(-13L, 1L)))
# CHECK-NEXT: [1] -13
print(suppressWarnings(unclass(structure(-13L, class = "modbox") + structure(9L, class = "modbox"))))
# CHECK-NEXT: [1] 93
print(suppressWarnings(score(structure(-13L, class = c("tier2", "tier1")), 2L)))
# CHECK-NEXT: [1] 184
print(suppressWarnings(score(structure(-13L, class = "tier1"), 2L)))
# CHECK-NEXT: [1] -16
print(suppressWarnings(score(-13L, 2L)))
# CHECK-NEXT: [1] -26
print(suppressWarnings(unclass(structure(-13L, class = "modbox") + structure(18L, class = "modbox"))))
# CHECK-NEXT: [1] 5
print(suppressWarnings(score(structure(-13L, class = c("tier2", "tier1")), 3L)))
# CHECK-NEXT: [1] 271
print(suppressWarnings(score(structure(-13L, class = "tier1"), 3L)))
# CHECK-NEXT: [1] -29
print(suppressWarnings(score(-13L, 3L)))
# CHECK-NEXT: [1] -39
print(suppressWarnings(unclass(structure(-13L, class = "modbox") + structure(27L, class = "modbox"))))
# CHECK-NEXT: [1] 14
print(suppressWarnings(score(structure(-13L, class = c("tier2", "tier1")), -1L)))
# CHECK-NEXT: [1] -77
print(suppressWarnings(score(structure(-13L, class = "tier1"), -1L)))
# CHECK-NEXT: [1] 23
print(suppressWarnings(score(-13L, -1L)))
# CHECK-NEXT: [1] 13
print(suppressWarnings(unclass(structure(-13L, class = "modbox") + structure(-9L, class = "modbox"))))
# CHECK-NEXT: [1] 75
print(suppressWarnings(score(structure(-12L, class = c("tier2", "tier1")), 1L)))
# CHECK-NEXT: [1] 98
print(suppressWarnings(score(structure(-12L, class = "tier1"), 1L)))
# CHECK-NEXT: [1] -2
print(suppressWarnings(score(-12L, 1L)))
# CHECK-NEXT: [1] -12
print(suppressWarnings(unclass(structure(-12L, class = "modbox") + structure(9L, class = "modbox"))))
# CHECK-NEXT: [1] 94
print(suppressWarnings(score(structure(-12L, class = c("tier2", "tier1")), 2L)))
# CHECK-NEXT: [1] 186
print(suppressWarnings(score(structure(-12L, class = "tier1"), 2L)))
# CHECK-NEXT: [1] -14
print(suppressWarnings(score(-12L, 2L)))
# CHECK-NEXT: [1] -24
print(suppressWarnings(unclass(structure(-12L, class = "modbox") + structure(18L, class = "modbox"))))
# CHECK-NEXT: [1] 6
print(suppressWarnings(score(structure(-12L, class = c("tier2", "tier1")), 3L)))
# CHECK-NEXT: [1] 274
print(suppressWarnings(score(structure(-12L, class = "tier1"), 3L)))
# CHECK-NEXT: [1] -26
print(suppressWarnings(score(-12L, 3L)))
# CHECK-NEXT: [1] -36
print(suppressWarnings(unclass(structure(-12L, class = "modbox") + structure(27L, class = "modbox"))))
# CHECK-NEXT: [1] 15
print(suppressWarnings(score(structure(-12L, class = c("tier2", "tier1")), -1L)))
# CHECK-NEXT: [1] -78
print(suppressWarnings(score(structure(-12L, class = "tier1"), -1L)))
# CHECK-NEXT: [1] 22
print(suppressWarnings(score(-12L, -1L)))
# CHECK-NEXT: [1] 12
print(suppressWarnings(unclass(structure(-12L, class = "modbox") + structure(-9L, class = "modbox"))))
# CHECK-NEXT: [1] 76
print(suppressWarnings(score(structure(-11L, class = c("tier2", "tier1")), 1L)))
# CHECK-NEXT: [1] 99
print(suppressWarnings(score(structure(-11L, class = "tier1"), 1L)))
# CHECK-NEXT: [1] -1
print(suppressWarnings(score(-11L, 1L)))
# CHECK-NEXT: [1] -11
print(suppressWarnings(unclass(structure(-11L, class = "modbox") + structure(9L, class = "modbox"))))
# CHECK-NEXT: [1] 95
print(suppressWarnings(score(structure(-11L, class = c("tier2", "tier1")), 2L)))
# CHECK-NEXT: [1] 188
print(suppressWarnings(score(structure(-11L, class = "tier1"), 2L)))
# CHECK-NEXT: [1] -12
print(suppressWarnings(score(-11L, 2L)))
# CHECK-NEXT: [1] -22
print(suppressWarnings(unclass(structure(-11L, class = "modbox") + structure(18L, class = "modbox"))))
# CHECK-NEXT: [1] 7
print(suppressWarnings(score(structure(-11L, class = c("tier2", "tier1")), 3L)))
# CHECK-NEXT: [1] 277
print(suppressWarnings(score(structure(-11L, class = "tier1"), 3L)))
# CHECK-NEXT: [1] -23
print(suppressWarnings(score(-11L, 3L)))
# CHECK-NEXT: [1] -33
print(suppressWarnings(unclass(structure(-11L, class = "modbox") + structure(27L, class = "modbox"))))
# CHECK-NEXT: [1] 16
print(suppressWarnings(score(structure(-11L, class = c("tier2", "tier1")), -1L)))
# CHECK-NEXT: [1] -79
print(suppressWarnings(score(structure(-11L, class = "tier1"), -1L)))
# CHECK-NEXT: [1] 21
print(suppressWarnings(score(-11L, -1L)))
# CHECK-NEXT: [1] 11
print(suppressWarnings(unclass(structure(-11L, class = "modbox") + structure(-9L, class = "modbox"))))
# CHECK-NEXT: [1] 77
print(suppressWarnings(score(structure(-10L, class = c("tier2", "tier1")), 1L)))
# CHECK-NEXT: [1] 100
print(suppressWarnings(score(structure(-10L, class = "tier1"), 1L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings(score(-10L, 1L)))
# CHECK-NEXT: [1] -10
print(suppressWarnings(unclass(structure(-10L, class = "modbox") + structure(9L, class = "modbox"))))
# CHECK-NEXT: [1] 96
print(suppressWarnings(score(structure(-10L, class = c("tier2", "tier1")), 2L)))
# CHECK-NEXT: [1] 190
print(suppressWarnings(score(structure(-10L, class = "tier1"), 2L)))
# CHECK-NEXT: [1] -10
print(suppressWarnings(score(-10L, 2L)))
# CHECK-NEXT: [1] -20
print(suppressWarnings(unclass(structure(-10L, class = "modbox") + structure(18L, class = "modbox"))))
# CHECK-NEXT: [1] 8
print(suppressWarnings(score(structure(-10L, class = c("tier2", "tier1")), 3L)))
# CHECK-NEXT: [1] 280
print(suppressWarnings(score(structure(-10L, class = "tier1"), 3L)))
# CHECK-NEXT: [1] -20
print(suppressWarnings(score(-10L, 3L)))
# CHECK-NEXT: [1] -30
print(suppressWarnings(unclass(structure(-10L, class = "modbox") + structure(27L, class = "modbox"))))
# CHECK-NEXT: [1] 17
print(suppressWarnings(score(structure(-10L, class = c("tier2", "tier1")), -1L)))
# CHECK-NEXT: [1] -80
print(suppressWarnings(score(structure(-10L, class = "tier1"), -1L)))
# CHECK-NEXT: [1] 20
print(suppressWarnings(score(-10L, -1L)))
# CHECK-NEXT: [1] 10
print(suppressWarnings(unclass(structure(-10L, class = "modbox") + structure(-9L, class = "modbox"))))
# CHECK-NEXT: [1] 78
print(suppressWarnings(score(structure(-9L, class = c("tier2", "tier1")), 1L)))
# CHECK-NEXT: [1] 101
print(suppressWarnings(score(structure(-9L, class = "tier1"), 1L)))
# CHECK-NEXT: [1] 1
print(suppressWarnings(score(-9L, 1L)))
# CHECK-NEXT: [1] -9
print(suppressWarnings(unclass(structure(-9L, class = "modbox") + structure(9L, class = "modbox"))))
# CHECK-NEXT: [1] 0
print(suppressWarnings(score(structure(-9L, class = c("tier2", "tier1")), 2L)))
# CHECK-NEXT: [1] 192
print(suppressWarnings(score(structure(-9L, class = "tier1"), 2L)))
# CHECK-NEXT: [1] -8
print(suppressWarnings(score(-9L, 2L)))
# CHECK-NEXT: [1] -18
print(suppressWarnings(unclass(structure(-9L, class = "modbox") + structure(18L, class = "modbox"))))
# CHECK-NEXT: [1] 9
print(suppressWarnings(score(structure(-9L, class = c("tier2", "tier1")), 3L)))
# CHECK-NEXT: [1] 283
print(suppressWarnings(score(structure(-9L, class = "tier1"), 3L)))
# CHECK-NEXT: [1] -17
print(suppressWarnings(score(-9L, 3L)))
# CHECK-NEXT: [1] -27
print(suppressWarnings(unclass(structure(-9L, class = "modbox") + structure(27L, class = "modbox"))))
# CHECK-NEXT: [1] 18
print(suppressWarnings(score(structure(-9L, class = c("tier2", "tier1")), -1L)))
# CHECK-NEXT: [1] -81
print(suppressWarnings(score(structure(-9L, class = "tier1"), -1L)))
# CHECK-NEXT: [1] 19
print(suppressWarnings(score(-9L, -1L)))
# CHECK-NEXT: [1] 9
print(suppressWarnings(unclass(structure(-9L, class = "modbox") + structure(-9L, class = "modbox"))))
# CHECK-NEXT: [1] 79
print(suppressWarnings(score(structure(-8L, class = c("tier2", "tier1")), 1L)))
# CHECK-NEXT: [1] 102
print(suppressWarnings(score(structure(-8L, class = "tier1"), 1L)))
# CHECK-NEXT: [1] 2
print(suppressWarnings(score(-8L, 1L)))
# CHECK-NEXT: [1] -8
print(suppressWarnings(unclass(structure(-8L, class = "modbox") + structure(9L, class = "modbox"))))
# CHECK-NEXT: [1] 1
print(suppressWarnings(score(structure(-8L, class = c("tier2", "tier1")), 2L)))
# CHECK-NEXT: [1] 194
print(suppressWarnings(score(structure(-8L, class = "tier1"), 2L)))
# CHECK-NEXT: [1] -6
print(suppressWarnings(score(-8L, 2L)))
# CHECK-NEXT: [1] -16
print(suppressWarnings(unclass(structure(-8L, class = "modbox") + structure(18L, class = "modbox"))))
# CHECK-NEXT: [1] 10
print(suppressWarnings(score(structure(-8L, class = c("tier2", "tier1")), 3L)))
# CHECK-NEXT: [1] 286
print(suppressWarnings(score(structure(-8L, class = "tier1"), 3L)))
# CHECK-NEXT: [1] -14
print(suppressWarnings(score(-8L, 3L)))
# CHECK-NEXT: [1] -24
print(suppressWarnings(unclass(structure(-8L, class = "modbox") + structure(27L, class = "modbox"))))
# CHECK-NEXT: [1] 19
print(suppressWarnings(score(structure(-8L, class = c("tier2", "tier1")), -1L)))
# CHECK-NEXT: [1] -82
print(suppressWarnings(score(structure(-8L, class = "tier1"), -1L)))
# CHECK-NEXT: [1] 18
print(suppressWarnings(score(-8L, -1L)))
# CHECK-NEXT: [1] 8
print(suppressWarnings(unclass(structure(-8L, class = "modbox") + structure(-9L, class = "modbox"))))
# CHECK-NEXT: [1] 80
print(suppressWarnings(score(structure(-7L, class = c("tier2", "tier1")), 1L)))
# CHECK-NEXT: [1] 103
print(suppressWarnings(score(structure(-7L, class = "tier1"), 1L)))
# CHECK-NEXT: [1] 3
print(suppressWarnings(score(-7L, 1L)))
# CHECK-NEXT: [1] -7
print(suppressWarnings(unclass(structure(-7L, class = "modbox") + structure(9L, class = "modbox"))))
# CHECK-NEXT: [1] 2
print(suppressWarnings(score(structure(-7L, class = c("tier2", "tier1")), 2L)))
# CHECK-NEXT: [1] 196
print(suppressWarnings(score(structure(-7L, class = "tier1"), 2L)))
# CHECK-NEXT: [1] -4
print(suppressWarnings(score(-7L, 2L)))
# CHECK-NEXT: [1] -14
print(suppressWarnings(unclass(structure(-7L, class = "modbox") + structure(18L, class = "modbox"))))
# CHECK-NEXT: [1] 11
print(suppressWarnings(score(structure(-7L, class = c("tier2", "tier1")), 3L)))
# CHECK-NEXT: [1] 289
print(suppressWarnings(score(structure(-7L, class = "tier1"), 3L)))
# CHECK-NEXT: [1] -11
print(suppressWarnings(score(-7L, 3L)))
# CHECK-NEXT: [1] -21
print(suppressWarnings(unclass(structure(-7L, class = "modbox") + structure(27L, class = "modbox"))))
# CHECK-NEXT: [1] 20
print(suppressWarnings(score(structure(-7L, class = c("tier2", "tier1")), -1L)))
# CHECK-NEXT: [1] -83
print(suppressWarnings(score(structure(-7L, class = "tier1"), -1L)))
# CHECK-NEXT: [1] 17
print(suppressWarnings(score(-7L, -1L)))
# CHECK-NEXT: [1] 7
print(suppressWarnings(unclass(structure(-7L, class = "modbox") + structure(-9L, class = "modbox"))))
# CHECK-NEXT: [1] 81
print(suppressWarnings(score(structure(-6L, class = c("tier2", "tier1")), 1L)))
# CHECK-NEXT: [1] 104
print(suppressWarnings(score(structure(-6L, class = "tier1"), 1L)))
# CHECK-NEXT: [1] 4
print(suppressWarnings(score(-6L, 1L)))
# CHECK-NEXT: [1] -6
print(suppressWarnings(unclass(structure(-6L, class = "modbox") + structure(9L, class = "modbox"))))
# CHECK-NEXT: [1] 3
print(suppressWarnings(score(structure(-6L, class = c("tier2", "tier1")), 2L)))
# CHECK-NEXT: [1] 198
print(suppressWarnings(score(structure(-6L, class = "tier1"), 2L)))
# CHECK-NEXT: [1] -2
print(suppressWarnings(score(-6L, 2L)))
# CHECK-NEXT: [1] -12
print(suppressWarnings(unclass(structure(-6L, class = "modbox") + structure(18L, class = "modbox"))))
# CHECK-NEXT: [1] 12
print(suppressWarnings(score(structure(-6L, class = c("tier2", "tier1")), 3L)))
# CHECK-NEXT: [1] 292
print(suppressWarnings(score(structure(-6L, class = "tier1"), 3L)))
# CHECK-NEXT: [1] -8
print(suppressWarnings(score(-6L, 3L)))
# CHECK-NEXT: [1] -18
print(suppressWarnings(unclass(structure(-6L, class = "modbox") + structure(27L, class = "modbox"))))
# CHECK-NEXT: [1] 21
print(suppressWarnings(score(structure(-6L, class = c("tier2", "tier1")), -1L)))
# CHECK-NEXT: [1] -84
print(suppressWarnings(score(structure(-6L, class = "tier1"), -1L)))
# CHECK-NEXT: [1] 16
print(suppressWarnings(score(-6L, -1L)))
# CHECK-NEXT: [1] 6
print(suppressWarnings(unclass(structure(-6L, class = "modbox") + structure(-9L, class = "modbox"))))
# CHECK-NEXT: [1] 82
print(suppressWarnings(score(structure(-5L, class = c("tier2", "tier1")), 1L)))
# CHECK-NEXT: [1] 105
print(suppressWarnings(score(structure(-5L, class = "tier1"), 1L)))
# CHECK-NEXT: [1] 5
print(suppressWarnings(score(-5L, 1L)))
# CHECK-NEXT: [1] -5
print(suppressWarnings(unclass(structure(-5L, class = "modbox") + structure(9L, class = "modbox"))))
# CHECK-NEXT: [1] 4
print(suppressWarnings(score(structure(-5L, class = c("tier2", "tier1")), 2L)))
# CHECK-NEXT: [1] 200
print(suppressWarnings(score(structure(-5L, class = "tier1"), 2L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings(score(-5L, 2L)))
# CHECK-NEXT: [1] -10
print(suppressWarnings(unclass(structure(-5L, class = "modbox") + structure(18L, class = "modbox"))))
# CHECK-NEXT: [1] 13
print(suppressWarnings(score(structure(-5L, class = c("tier2", "tier1")), 3L)))
# CHECK-NEXT: [1] 295
print(suppressWarnings(score(structure(-5L, class = "tier1"), 3L)))
# CHECK-NEXT: [1] -5
print(suppressWarnings(score(-5L, 3L)))
# CHECK-NEXT: [1] -15
print(suppressWarnings(unclass(structure(-5L, class = "modbox") + structure(27L, class = "modbox"))))
# CHECK-NEXT: [1] 22
print(suppressWarnings(score(structure(-5L, class = c("tier2", "tier1")), -1L)))
# CHECK-NEXT: [1] -85
print(suppressWarnings(score(structure(-5L, class = "tier1"), -1L)))
# CHECK-NEXT: [1] 15
print(suppressWarnings(score(-5L, -1L)))
# CHECK-NEXT: [1] 5
print(suppressWarnings(unclass(structure(-5L, class = "modbox") + structure(-9L, class = "modbox"))))
# CHECK-NEXT: [1] 83
print(suppressWarnings(score(structure(-4L, class = c("tier2", "tier1")), 1L)))
# CHECK-NEXT: [1] 106
print(suppressWarnings(score(structure(-4L, class = "tier1"), 1L)))
# CHECK-NEXT: [1] 6
print(suppressWarnings(score(-4L, 1L)))
# CHECK-NEXT: [1] -4
print(suppressWarnings(unclass(structure(-4L, class = "modbox") + structure(9L, class = "modbox"))))
# CHECK-NEXT: [1] 5
print(suppressWarnings(score(structure(-4L, class = c("tier2", "tier1")), 2L)))
# CHECK-NEXT: [1] 202
print(suppressWarnings(score(structure(-4L, class = "tier1"), 2L)))
# CHECK-NEXT: [1] 2
print(suppressWarnings(score(-4L, 2L)))
# CHECK-NEXT: [1] -8
print(suppressWarnings(unclass(structure(-4L, class = "modbox") + structure(18L, class = "modbox"))))
# CHECK-NEXT: [1] 14
print(suppressWarnings(score(structure(-4L, class = c("tier2", "tier1")), 3L)))
# CHECK-NEXT: [1] 298
print(suppressWarnings(score(structure(-4L, class = "tier1"), 3L)))
# CHECK-NEXT: [1] -2
print(suppressWarnings(score(-4L, 3L)))
# CHECK-NEXT: [1] -12
print(suppressWarnings(unclass(structure(-4L, class = "modbox") + structure(27L, class = "modbox"))))
# CHECK-NEXT: [1] 23
print(suppressWarnings(score(structure(-4L, class = c("tier2", "tier1")), -1L)))
# CHECK-NEXT: [1] -86
print(suppressWarnings(score(structure(-4L, class = "tier1"), -1L)))
# CHECK-NEXT: [1] 14
print(suppressWarnings(score(-4L, -1L)))
# CHECK-NEXT: [1] 4
print(suppressWarnings(unclass(structure(-4L, class = "modbox") + structure(-9L, class = "modbox"))))
# CHECK-NEXT: [1] 84
print(suppressWarnings(score(structure(-3L, class = c("tier2", "tier1")), 1L)))
# CHECK-NEXT: [1] 107
print(suppressWarnings(score(structure(-3L, class = "tier1"), 1L)))
# CHECK-NEXT: [1] 7
print(suppressWarnings(score(-3L, 1L)))
# CHECK-NEXT: [1] -3
print(suppressWarnings(unclass(structure(-3L, class = "modbox") + structure(9L, class = "modbox"))))
# CHECK-NEXT: [1] 6
print(suppressWarnings(score(structure(-3L, class = c("tier2", "tier1")), 2L)))
# CHECK-NEXT: [1] 204
print(suppressWarnings(score(structure(-3L, class = "tier1"), 2L)))
# CHECK-NEXT: [1] 4
print(suppressWarnings(score(-3L, 2L)))
# CHECK-NEXT: [1] -6
print(suppressWarnings(unclass(structure(-3L, class = "modbox") + structure(18L, class = "modbox"))))
# CHECK-NEXT: [1] 15
print(suppressWarnings(score(structure(-3L, class = c("tier2", "tier1")), 3L)))
# CHECK-NEXT: [1] 301
print(suppressWarnings(score(structure(-3L, class = "tier1"), 3L)))
# CHECK-NEXT: [1] 1
print(suppressWarnings(score(-3L, 3L)))
# CHECK-NEXT: [1] -9
print(suppressWarnings(unclass(structure(-3L, class = "modbox") + structure(27L, class = "modbox"))))
# CHECK-NEXT: [1] 24
print(suppressWarnings(score(structure(-3L, class = c("tier2", "tier1")), -1L)))
# CHECK-NEXT: [1] -87
print(suppressWarnings(score(structure(-3L, class = "tier1"), -1L)))
# CHECK-NEXT: [1] 13
print(suppressWarnings(score(-3L, -1L)))
# CHECK-NEXT: [1] 3
print(suppressWarnings(unclass(structure(-3L, class = "modbox") + structure(-9L, class = "modbox"))))
# CHECK-NEXT: [1] 85
print(suppressWarnings(score(structure(-2L, class = c("tier2", "tier1")), 1L)))
# CHECK-NEXT: [1] 108
print(suppressWarnings(score(structure(-2L, class = "tier1"), 1L)))
# CHECK-NEXT: [1] 8
print(suppressWarnings(score(-2L, 1L)))
# CHECK-NEXT: [1] -2
print(suppressWarnings(unclass(structure(-2L, class = "modbox") + structure(9L, class = "modbox"))))
# CHECK-NEXT: [1] 7
print(suppressWarnings(score(structure(-2L, class = c("tier2", "tier1")), 2L)))
# CHECK-NEXT: [1] 206
print(suppressWarnings(score(structure(-2L, class = "tier1"), 2L)))
# CHECK-NEXT: [1] 6
print(suppressWarnings(score(-2L, 2L)))
# CHECK-NEXT: [1] -4
print(suppressWarnings(unclass(structure(-2L, class = "modbox") + structure(18L, class = "modbox"))))
# CHECK-NEXT: [1] 16
print(suppressWarnings(score(structure(-2L, class = c("tier2", "tier1")), 3L)))
# CHECK-NEXT: [1] 304
print(suppressWarnings(score(structure(-2L, class = "tier1"), 3L)))
# CHECK-NEXT: [1] 4
print(suppressWarnings(score(-2L, 3L)))
# CHECK-NEXT: [1] -6
print(suppressWarnings(unclass(structure(-2L, class = "modbox") + structure(27L, class = "modbox"))))
# CHECK-NEXT: [1] 25
print(suppressWarnings(score(structure(-2L, class = c("tier2", "tier1")), -1L)))
# CHECK-NEXT: [1] -88
print(suppressWarnings(score(structure(-2L, class = "tier1"), -1L)))
# CHECK-NEXT: [1] 12
print(suppressWarnings(score(-2L, -1L)))
# CHECK-NEXT: [1] 2
print(suppressWarnings(unclass(structure(-2L, class = "modbox") + structure(-9L, class = "modbox"))))
# CHECK-NEXT: [1] 86
print(suppressWarnings(score(structure(-1L, class = c("tier2", "tier1")), 1L)))
# CHECK-NEXT: [1] 109
print(suppressWarnings(score(structure(-1L, class = "tier1"), 1L)))
# CHECK-NEXT: [1] 9
print(suppressWarnings(score(-1L, 1L)))
# CHECK-NEXT: [1] -1
print(suppressWarnings(unclass(structure(-1L, class = "modbox") + structure(9L, class = "modbox"))))
# CHECK-NEXT: [1] 8
print(suppressWarnings(score(structure(-1L, class = c("tier2", "tier1")), 2L)))
# CHECK-NEXT: [1] 208
print(suppressWarnings(score(structure(-1L, class = "tier1"), 2L)))
# CHECK-NEXT: [1] 8
print(suppressWarnings(score(-1L, 2L)))
# CHECK-NEXT: [1] -2
print(suppressWarnings(unclass(structure(-1L, class = "modbox") + structure(18L, class = "modbox"))))
# CHECK-NEXT: [1] 17
print(suppressWarnings(score(structure(-1L, class = c("tier2", "tier1")), 3L)))
# CHECK-NEXT: [1] 307
print(suppressWarnings(score(structure(-1L, class = "tier1"), 3L)))
# CHECK-NEXT: [1] 7
print(suppressWarnings(score(-1L, 3L)))
# CHECK-NEXT: [1] -3
print(suppressWarnings(unclass(structure(-1L, class = "modbox") + structure(27L, class = "modbox"))))
# CHECK-NEXT: [1] 26
print(suppressWarnings(score(structure(-1L, class = c("tier2", "tier1")), -1L)))
# CHECK-NEXT: [1] -89
print(suppressWarnings(score(structure(-1L, class = "tier1"), -1L)))
# CHECK-NEXT: [1] 11
print(suppressWarnings(score(-1L, -1L)))
# CHECK-NEXT: [1] 1
print(suppressWarnings(unclass(structure(-1L, class = "modbox") + structure(-9L, class = "modbox"))))
# CHECK-NEXT: [1] 87
print(suppressWarnings(score(structure(0L, class = c("tier2", "tier1")), 1L)))
# CHECK-NEXT: [1] 110
print(suppressWarnings(score(structure(0L, class = "tier1"), 1L)))
# CHECK-NEXT: [1] 10
print(suppressWarnings(score(0L, 1L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings(unclass(structure(0L, class = "modbox") + structure(9L, class = "modbox"))))
# CHECK-NEXT: [1] 9
print(suppressWarnings(score(structure(0L, class = c("tier2", "tier1")), 2L)))
# CHECK-NEXT: [1] 210
print(suppressWarnings(score(structure(0L, class = "tier1"), 2L)))
# CHECK-NEXT: [1] 10
print(suppressWarnings(score(0L, 2L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings(unclass(structure(0L, class = "modbox") + structure(18L, class = "modbox"))))
# CHECK-NEXT: [1] 18
print(suppressWarnings(score(structure(0L, class = c("tier2", "tier1")), 3L)))
# CHECK-NEXT: [1] 310
print(suppressWarnings(score(structure(0L, class = "tier1"), 3L)))
# CHECK-NEXT: [1] 10
print(suppressWarnings(score(0L, 3L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings(unclass(structure(0L, class = "modbox") + structure(27L, class = "modbox"))))
# CHECK-NEXT: [1] 27
print(suppressWarnings(score(structure(0L, class = c("tier2", "tier1")), -1L)))
# CHECK-NEXT: [1] -90
print(suppressWarnings(score(structure(0L, class = "tier1"), -1L)))
# CHECK-NEXT: [1] 10
print(suppressWarnings(score(0L, -1L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings(unclass(structure(0L, class = "modbox") + structure(-9L, class = "modbox"))))
# CHECK-NEXT: [1] 88
print(suppressWarnings(score(structure(1L, class = c("tier2", "tier1")), 1L)))
# CHECK-NEXT: [1] 111
print(suppressWarnings(score(structure(1L, class = "tier1"), 1L)))
# CHECK-NEXT: [1] 11
print(suppressWarnings(score(1L, 1L)))
# CHECK-NEXT: [1] 1
print(suppressWarnings(unclass(structure(1L, class = "modbox") + structure(9L, class = "modbox"))))
# CHECK-NEXT: [1] 10
print(suppressWarnings(score(structure(1L, class = c("tier2", "tier1")), 2L)))
# CHECK-NEXT: [1] 212
print(suppressWarnings(score(structure(1L, class = "tier1"), 2L)))
# CHECK-NEXT: [1] 12
print(suppressWarnings(score(1L, 2L)))
# CHECK-NEXT: [1] 2
print(suppressWarnings(unclass(structure(1L, class = "modbox") + structure(18L, class = "modbox"))))
# CHECK-NEXT: [1] 19
print(suppressWarnings(score(structure(1L, class = c("tier2", "tier1")), 3L)))
# CHECK-NEXT: [1] 313
print(suppressWarnings(score(structure(1L, class = "tier1"), 3L)))
# CHECK-NEXT: [1] 13
print(suppressWarnings(score(1L, 3L)))
# CHECK-NEXT: [1] 3
print(suppressWarnings(unclass(structure(1L, class = "modbox") + structure(27L, class = "modbox"))))
# CHECK-NEXT: [1] 28
print(suppressWarnings(score(structure(1L, class = c("tier2", "tier1")), -1L)))
# CHECK-NEXT: [1] -91
print(suppressWarnings(score(structure(1L, class = "tier1"), -1L)))
# CHECK-NEXT: [1] 9
print(suppressWarnings(score(1L, -1L)))
# CHECK-NEXT: [1] -1
print(suppressWarnings(unclass(structure(1L, class = "modbox") + structure(-9L, class = "modbox"))))
# CHECK-NEXT: [1] 89
print(suppressWarnings(score(structure(2L, class = c("tier2", "tier1")), 1L)))
# CHECK-NEXT: [1] 112
print(suppressWarnings(score(structure(2L, class = "tier1"), 1L)))
# CHECK-NEXT: [1] 12
print(suppressWarnings(score(2L, 1L)))
# CHECK-NEXT: [1] 2
print(suppressWarnings(unclass(structure(2L, class = "modbox") + structure(9L, class = "modbox"))))
# CHECK-NEXT: [1] 11
print(suppressWarnings(score(structure(2L, class = c("tier2", "tier1")), 2L)))
# CHECK-NEXT: [1] 214
print(suppressWarnings(score(structure(2L, class = "tier1"), 2L)))
# CHECK-NEXT: [1] 14
print(suppressWarnings(score(2L, 2L)))
# CHECK-NEXT: [1] 4
print(suppressWarnings(unclass(structure(2L, class = "modbox") + structure(18L, class = "modbox"))))
# CHECK-NEXT: [1] 20
print(suppressWarnings(score(structure(2L, class = c("tier2", "tier1")), 3L)))
# CHECK-NEXT: [1] 316
print(suppressWarnings(score(structure(2L, class = "tier1"), 3L)))
# CHECK-NEXT: [1] 16
print(suppressWarnings(score(2L, 3L)))
# CHECK-NEXT: [1] 6
print(suppressWarnings(unclass(structure(2L, class = "modbox") + structure(27L, class = "modbox"))))
# CHECK-NEXT: [1] 29
print(suppressWarnings(score(structure(2L, class = c("tier2", "tier1")), -1L)))
# CHECK-NEXT: [1] -92
print(suppressWarnings(score(structure(2L, class = "tier1"), -1L)))
# CHECK-NEXT: [1] 8
print(suppressWarnings(score(2L, -1L)))
# CHECK-NEXT: [1] -2
print(suppressWarnings(unclass(structure(2L, class = "modbox") + structure(-9L, class = "modbox"))))
# CHECK-NEXT: [1] 90
print(suppressWarnings(score(structure(3L, class = c("tier2", "tier1")), 1L)))
# CHECK-NEXT: [1] 113
print(suppressWarnings(score(structure(3L, class = "tier1"), 1L)))
# CHECK-NEXT: [1] 13
print(suppressWarnings(score(3L, 1L)))
# CHECK-NEXT: [1] 3
print(suppressWarnings(unclass(structure(3L, class = "modbox") + structure(9L, class = "modbox"))))
# CHECK-NEXT: [1] 12
print(suppressWarnings(score(structure(3L, class = c("tier2", "tier1")), 2L)))
# CHECK-NEXT: [1] 216
print(suppressWarnings(score(structure(3L, class = "tier1"), 2L)))
# CHECK-NEXT: [1] 16
print(suppressWarnings(score(3L, 2L)))
# CHECK-NEXT: [1] 6
print(suppressWarnings(unclass(structure(3L, class = "modbox") + structure(18L, class = "modbox"))))
# CHECK-NEXT: [1] 21
print(suppressWarnings(score(structure(3L, class = c("tier2", "tier1")), 3L)))
# CHECK-NEXT: [1] 319
print(suppressWarnings(score(structure(3L, class = "tier1"), 3L)))
# CHECK-NEXT: [1] 19
print(suppressWarnings(score(3L, 3L)))
# CHECK-NEXT: [1] 9
print(suppressWarnings(unclass(structure(3L, class = "modbox") + structure(27L, class = "modbox"))))
# CHECK-NEXT: [1] 30
print(suppressWarnings(score(structure(3L, class = c("tier2", "tier1")), -1L)))
# CHECK-NEXT: [1] -93
print(suppressWarnings(score(structure(3L, class = "tier1"), -1L)))
# CHECK-NEXT: [1] 7
print(suppressWarnings(score(3L, -1L)))
# CHECK-NEXT: [1] -3
print(suppressWarnings(unclass(structure(3L, class = "modbox") + structure(-9L, class = "modbox"))))
# CHECK-NEXT: [1] 91
print(suppressWarnings(score(structure(4L, class = c("tier2", "tier1")), 1L)))
# CHECK-NEXT: [1] 114
print(suppressWarnings(score(structure(4L, class = "tier1"), 1L)))
# CHECK-NEXT: [1] 14
print(suppressWarnings(score(4L, 1L)))
# CHECK-NEXT: [1] 4
print(suppressWarnings(unclass(structure(4L, class = "modbox") + structure(9L, class = "modbox"))))
# CHECK-NEXT: [1] 13
print(suppressWarnings(score(structure(4L, class = c("tier2", "tier1")), 2L)))
# CHECK-NEXT: [1] 218
print(suppressWarnings(score(structure(4L, class = "tier1"), 2L)))
# CHECK-NEXT: [1] 18
print(suppressWarnings(score(4L, 2L)))
# CHECK-NEXT: [1] 8
print(suppressWarnings(unclass(structure(4L, class = "modbox") + structure(18L, class = "modbox"))))
# CHECK-NEXT: [1] 22
print(suppressWarnings(score(structure(4L, class = c("tier2", "tier1")), 3L)))
# CHECK-NEXT: [1] 322
print(suppressWarnings(score(structure(4L, class = "tier1"), 3L)))
# CHECK-NEXT: [1] 22
print(suppressWarnings(score(4L, 3L)))
# CHECK-NEXT: [1] 12
print(suppressWarnings(unclass(structure(4L, class = "modbox") + structure(27L, class = "modbox"))))
# CHECK-NEXT: [1] 31
print(suppressWarnings(score(structure(4L, class = c("tier2", "tier1")), -1L)))
# CHECK-NEXT: [1] -94
print(suppressWarnings(score(structure(4L, class = "tier1"), -1L)))
# CHECK-NEXT: [1] 6
print(suppressWarnings(score(4L, -1L)))
# CHECK-NEXT: [1] -4
print(suppressWarnings(unclass(structure(4L, class = "modbox") + structure(-9L, class = "modbox"))))
# CHECK-NEXT: [1] 92
print(suppressWarnings(score(structure(5L, class = c("tier2", "tier1")), 1L)))
# CHECK-NEXT: [1] 115
print(suppressWarnings(score(structure(5L, class = "tier1"), 1L)))
# CHECK-NEXT: [1] 15
print(suppressWarnings(score(5L, 1L)))
# CHECK-NEXT: [1] 5
print(suppressWarnings(unclass(structure(5L, class = "modbox") + structure(9L, class = "modbox"))))
# CHECK-NEXT: [1] 14
print(suppressWarnings(score(structure(5L, class = c("tier2", "tier1")), 2L)))
# CHECK-NEXT: [1] 220
print(suppressWarnings(score(structure(5L, class = "tier1"), 2L)))
# CHECK-NEXT: [1] 20
print(suppressWarnings(score(5L, 2L)))
# CHECK-NEXT: [1] 10
print(suppressWarnings(unclass(structure(5L, class = "modbox") + structure(18L, class = "modbox"))))
# CHECK-NEXT: [1] 23
print(suppressWarnings(score(structure(5L, class = c("tier2", "tier1")), 3L)))
# CHECK-NEXT: [1] 325
print(suppressWarnings(score(structure(5L, class = "tier1"), 3L)))
# CHECK-NEXT: [1] 25
print(suppressWarnings(score(5L, 3L)))
# CHECK-NEXT: [1] 15
print(suppressWarnings(unclass(structure(5L, class = "modbox") + structure(27L, class = "modbox"))))
# CHECK-NEXT: [1] 32
print(suppressWarnings(score(structure(5L, class = c("tier2", "tier1")), -1L)))
# CHECK-NEXT: [1] -95
print(suppressWarnings(score(structure(5L, class = "tier1"), -1L)))
# CHECK-NEXT: [1] 5
print(suppressWarnings(score(5L, -1L)))
# CHECK-NEXT: [1] -5
print(suppressWarnings(unclass(structure(5L, class = "modbox") + structure(-9L, class = "modbox"))))
# CHECK-NEXT: [1] 93
print(suppressWarnings(score(structure(6L, class = c("tier2", "tier1")), 1L)))
# CHECK-NEXT: [1] 116
print(suppressWarnings(score(structure(6L, class = "tier1"), 1L)))
# CHECK-NEXT: [1] 16
print(suppressWarnings(score(6L, 1L)))
# CHECK-NEXT: [1] 6
print(suppressWarnings(unclass(structure(6L, class = "modbox") + structure(9L, class = "modbox"))))
# CHECK-NEXT: [1] 15
print(suppressWarnings(score(structure(6L, class = c("tier2", "tier1")), 2L)))
# CHECK-NEXT: [1] 222
print(suppressWarnings(score(structure(6L, class = "tier1"), 2L)))
# CHECK-NEXT: [1] 22
print(suppressWarnings(score(6L, 2L)))
# CHECK-NEXT: [1] 12
print(suppressWarnings(unclass(structure(6L, class = "modbox") + structure(18L, class = "modbox"))))
# CHECK-NEXT: [1] 24
print(suppressWarnings(score(structure(6L, class = c("tier2", "tier1")), 3L)))
# CHECK-NEXT: [1] 328
print(suppressWarnings(score(structure(6L, class = "tier1"), 3L)))
# CHECK-NEXT: [1] 28
print(suppressWarnings(score(6L, 3L)))
# CHECK-NEXT: [1] 18
print(suppressWarnings(unclass(structure(6L, class = "modbox") + structure(27L, class = "modbox"))))
# CHECK-NEXT: [1] 33
print(suppressWarnings(score(structure(6L, class = c("tier2", "tier1")), -1L)))
# CHECK-NEXT: [1] -96
print(suppressWarnings(score(structure(6L, class = "tier1"), -1L)))
# CHECK-NEXT: [1] 4
print(suppressWarnings(score(6L, -1L)))
# CHECK-NEXT: [1] -6
print(suppressWarnings(unclass(structure(6L, class = "modbox") + structure(-9L, class = "modbox"))))
# CHECK-NEXT: [1] 94
print(suppressWarnings(score(structure(7L, class = c("tier2", "tier1")), 1L)))
# CHECK-NEXT: [1] 117
print(suppressWarnings(score(structure(7L, class = "tier1"), 1L)))
# CHECK-NEXT: [1] 17
print(suppressWarnings(score(7L, 1L)))
# CHECK-NEXT: [1] 7
print(suppressWarnings(unclass(structure(7L, class = "modbox") + structure(9L, class = "modbox"))))
# CHECK-NEXT: [1] 16
print(suppressWarnings(score(structure(7L, class = c("tier2", "tier1")), 2L)))
# CHECK-NEXT: [1] 224
print(suppressWarnings(score(structure(7L, class = "tier1"), 2L)))
# CHECK-NEXT: [1] 24
print(suppressWarnings(score(7L, 2L)))
# CHECK-NEXT: [1] 14
print(suppressWarnings(unclass(structure(7L, class = "modbox") + structure(18L, class = "modbox"))))
# CHECK-NEXT: [1] 25
print(suppressWarnings(score(structure(7L, class = c("tier2", "tier1")), 3L)))
# CHECK-NEXT: [1] 331
print(suppressWarnings(score(structure(7L, class = "tier1"), 3L)))
# CHECK-NEXT: [1] 31
print(suppressWarnings(score(7L, 3L)))
# CHECK-NEXT: [1] 21
print(suppressWarnings(unclass(structure(7L, class = "modbox") + structure(27L, class = "modbox"))))
# CHECK-NEXT: [1] 34
print(suppressWarnings(score(structure(7L, class = c("tier2", "tier1")), -1L)))
# CHECK-NEXT: [1] -97
print(suppressWarnings(score(structure(7L, class = "tier1"), -1L)))
# CHECK-NEXT: [1] 3
print(suppressWarnings(score(7L, -1L)))
# CHECK-NEXT: [1] -7
print(suppressWarnings(unclass(structure(7L, class = "modbox") + structure(-9L, class = "modbox"))))
# CHECK-NEXT: [1] 95
print(suppressWarnings(score(structure(8L, class = c("tier2", "tier1")), 1L)))
# CHECK-NEXT: [1] 118
print(suppressWarnings(score(structure(8L, class = "tier1"), 1L)))
# CHECK-NEXT: [1] 18
print(suppressWarnings(score(8L, 1L)))
# CHECK-NEXT: [1] 8
print(suppressWarnings(unclass(structure(8L, class = "modbox") + structure(9L, class = "modbox"))))
# CHECK-NEXT: [1] 17
print(suppressWarnings(score(structure(8L, class = c("tier2", "tier1")), 2L)))
# CHECK-NEXT: [1] 226
print(suppressWarnings(score(structure(8L, class = "tier1"), 2L)))
# CHECK-NEXT: [1] 26
print(suppressWarnings(score(8L, 2L)))
# CHECK-NEXT: [1] 16
print(suppressWarnings(unclass(structure(8L, class = "modbox") + structure(18L, class = "modbox"))))
# CHECK-NEXT: [1] 26
print(suppressWarnings(score(structure(8L, class = c("tier2", "tier1")), 3L)))
# CHECK-NEXT: [1] 334
print(suppressWarnings(score(structure(8L, class = "tier1"), 3L)))
# CHECK-NEXT: [1] 34
print(suppressWarnings(score(8L, 3L)))
# CHECK-NEXT: [1] 24
print(suppressWarnings(unclass(structure(8L, class = "modbox") + structure(27L, class = "modbox"))))
# CHECK-NEXT: [1] 35
print(suppressWarnings(score(structure(8L, class = c("tier2", "tier1")), -1L)))
# CHECK-NEXT: [1] -98
print(suppressWarnings(score(structure(8L, class = "tier1"), -1L)))
# CHECK-NEXT: [1] 2
print(suppressWarnings(score(8L, -1L)))
# CHECK-NEXT: [1] -8
print(suppressWarnings(unclass(structure(8L, class = "modbox") + structure(-9L, class = "modbox"))))
# CHECK-NEXT: [1] 96
print(suppressWarnings(score(structure(9L, class = c("tier2", "tier1")), 1L)))
# CHECK-NEXT: [1] 119
print(suppressWarnings(score(structure(9L, class = "tier1"), 1L)))
# CHECK-NEXT: [1] 19
print(suppressWarnings(score(9L, 1L)))
# CHECK-NEXT: [1] 9
print(suppressWarnings(unclass(structure(9L, class = "modbox") + structure(9L, class = "modbox"))))
# CHECK-NEXT: [1] 18
print(suppressWarnings(score(structure(9L, class = c("tier2", "tier1")), 2L)))
# CHECK-NEXT: [1] 228
print(suppressWarnings(score(structure(9L, class = "tier1"), 2L)))
# CHECK-NEXT: [1] 28
print(suppressWarnings(score(9L, 2L)))
# CHECK-NEXT: [1] 18
print(suppressWarnings(unclass(structure(9L, class = "modbox") + structure(18L, class = "modbox"))))
# CHECK-NEXT: [1] 27
print(suppressWarnings(score(structure(9L, class = c("tier2", "tier1")), 3L)))
# CHECK-NEXT: [1] 337
print(suppressWarnings(score(structure(9L, class = "tier1"), 3L)))
# CHECK-NEXT: [1] 37
print(suppressWarnings(score(9L, 3L)))
# CHECK-NEXT: [1] 27
print(suppressWarnings(unclass(structure(9L, class = "modbox") + structure(27L, class = "modbox"))))
# CHECK-NEXT: [1] 36
print(suppressWarnings(score(structure(9L, class = c("tier2", "tier1")), -1L)))
# CHECK-NEXT: [1] -99
print(suppressWarnings(score(structure(9L, class = "tier1"), -1L)))
# CHECK-NEXT: [1] 1
print(suppressWarnings(score(9L, -1L)))
# CHECK-NEXT: [1] -9
print(suppressWarnings(unclass(structure(9L, class = "modbox") + structure(-9L, class = "modbox"))))
# CHECK-NEXT: [1] 0
print(suppressWarnings(score(structure(10L, class = c("tier2", "tier1")), 1L)))
# CHECK-NEXT: [1] 120
print(suppressWarnings(score(structure(10L, class = "tier1"), 1L)))
# CHECK-NEXT: [1] 20
print(suppressWarnings(score(10L, 1L)))
# CHECK-NEXT: [1] 10
print(suppressWarnings(unclass(structure(10L, class = "modbox") + structure(9L, class = "modbox"))))
# CHECK-NEXT: [1] 19
print(suppressWarnings(score(structure(10L, class = c("tier2", "tier1")), 2L)))
# CHECK-NEXT: [1] 230
print(suppressWarnings(score(structure(10L, class = "tier1"), 2L)))
# CHECK-NEXT: [1] 30
print(suppressWarnings(score(10L, 2L)))
# CHECK-NEXT: [1] 20
print(suppressWarnings(unclass(structure(10L, class = "modbox") + structure(18L, class = "modbox"))))
# CHECK-NEXT: [1] 28
print(suppressWarnings(score(structure(10L, class = c("tier2", "tier1")), 3L)))
# CHECK-NEXT: [1] 340
print(suppressWarnings(score(structure(10L, class = "tier1"), 3L)))
# CHECK-NEXT: [1] 40
print(suppressWarnings(score(10L, 3L)))
# CHECK-NEXT: [1] 30
print(suppressWarnings(unclass(structure(10L, class = "modbox") + structure(27L, class = "modbox"))))
# CHECK-NEXT: [1] 37
print(suppressWarnings(score(structure(10L, class = c("tier2", "tier1")), -1L)))
# CHECK-NEXT: [1] -100
print(suppressWarnings(score(structure(10L, class = "tier1"), -1L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings(score(10L, -1L)))
# CHECK-NEXT: [1] -10
print(suppressWarnings(unclass(structure(10L, class = "modbox") + structure(-9L, class = "modbox"))))
# CHECK-NEXT: [1] 1
print(suppressWarnings(score(structure(11L, class = c("tier2", "tier1")), 1L)))
# CHECK-NEXT: [1] 121
print(suppressWarnings(score(structure(11L, class = "tier1"), 1L)))
# CHECK-NEXT: [1] 21
print(suppressWarnings(score(11L, 1L)))
# CHECK-NEXT: [1] 11
print(suppressWarnings(unclass(structure(11L, class = "modbox") + structure(9L, class = "modbox"))))
# CHECK-NEXT: [1] 20
print(suppressWarnings(score(structure(11L, class = c("tier2", "tier1")), 2L)))
# CHECK-NEXT: [1] 232
print(suppressWarnings(score(structure(11L, class = "tier1"), 2L)))
# CHECK-NEXT: [1] 32
print(suppressWarnings(score(11L, 2L)))
# CHECK-NEXT: [1] 22
print(suppressWarnings(unclass(structure(11L, class = "modbox") + structure(18L, class = "modbox"))))
# CHECK-NEXT: [1] 29
print(suppressWarnings(score(structure(11L, class = c("tier2", "tier1")), 3L)))
# CHECK-NEXT: [1] 343
print(suppressWarnings(score(structure(11L, class = "tier1"), 3L)))
# CHECK-NEXT: [1] 43
print(suppressWarnings(score(11L, 3L)))
# CHECK-NEXT: [1] 33
print(suppressWarnings(unclass(structure(11L, class = "modbox") + structure(27L, class = "modbox"))))
# CHECK-NEXT: [1] 38
print(suppressWarnings(score(structure(11L, class = c("tier2", "tier1")), -1L)))
# CHECK-NEXT: [1] -101
print(suppressWarnings(score(structure(11L, class = "tier1"), -1L)))
# CHECK-NEXT: [1] -1
print(suppressWarnings(score(11L, -1L)))
# CHECK-NEXT: [1] -11
print(suppressWarnings(unclass(structure(11L, class = "modbox") + structure(-9L, class = "modbox"))))
# CHECK-NEXT: [1] 2
print(suppressWarnings(score(structure(12L, class = c("tier2", "tier1")), 1L)))
# CHECK-NEXT: [1] 122
print(suppressWarnings(score(structure(12L, class = "tier1"), 1L)))
# CHECK-NEXT: [1] 22
print(suppressWarnings(score(12L, 1L)))
# CHECK-NEXT: [1] 12
print(suppressWarnings(unclass(structure(12L, class = "modbox") + structure(9L, class = "modbox"))))
# CHECK-NEXT: [1] 21
print(suppressWarnings(score(structure(12L, class = c("tier2", "tier1")), 2L)))
# CHECK-NEXT: [1] 234
print(suppressWarnings(score(structure(12L, class = "tier1"), 2L)))
# CHECK-NEXT: [1] 34
print(suppressWarnings(score(12L, 2L)))
# CHECK-NEXT: [1] 24
print(suppressWarnings(unclass(structure(12L, class = "modbox") + structure(18L, class = "modbox"))))
# CHECK-NEXT: [1] 30
print(suppressWarnings(score(structure(12L, class = c("tier2", "tier1")), 3L)))
# CHECK-NEXT: [1] 346
print(suppressWarnings(score(structure(12L, class = "tier1"), 3L)))
# CHECK-NEXT: [1] 46
print(suppressWarnings(score(12L, 3L)))
# CHECK-NEXT: [1] 36
print(suppressWarnings(unclass(structure(12L, class = "modbox") + structure(27L, class = "modbox"))))
# CHECK-NEXT: [1] 39
print(suppressWarnings(score(structure(12L, class = c("tier2", "tier1")), -1L)))
# CHECK-NEXT: [1] -102
print(suppressWarnings(score(structure(12L, class = "tier1"), -1L)))
# CHECK-NEXT: [1] -2
print(suppressWarnings(score(12L, -1L)))
# CHECK-NEXT: [1] -12
print(suppressWarnings(unclass(structure(12L, class = "modbox") + structure(-9L, class = "modbox"))))
# CHECK-NEXT: [1] 3
print(suppressWarnings(score(structure(13L, class = c("tier2", "tier1")), 1L)))
# CHECK-NEXT: [1] 123
print(suppressWarnings(score(structure(13L, class = "tier1"), 1L)))
# CHECK-NEXT: [1] 23
print(suppressWarnings(score(13L, 1L)))
# CHECK-NEXT: [1] 13
print(suppressWarnings(unclass(structure(13L, class = "modbox") + structure(9L, class = "modbox"))))
# CHECK-NEXT: [1] 22
print(suppressWarnings(score(structure(13L, class = c("tier2", "tier1")), 2L)))
# CHECK-NEXT: [1] 236
print(suppressWarnings(score(structure(13L, class = "tier1"), 2L)))
# CHECK-NEXT: [1] 36
print(suppressWarnings(score(13L, 2L)))
# CHECK-NEXT: [1] 26
print(suppressWarnings(unclass(structure(13L, class = "modbox") + structure(18L, class = "modbox"))))
# CHECK-NEXT: [1] 31
print(suppressWarnings(score(structure(13L, class = c("tier2", "tier1")), 3L)))
# CHECK-NEXT: [1] 349
print(suppressWarnings(score(structure(13L, class = "tier1"), 3L)))
# CHECK-NEXT: [1] 49
print(suppressWarnings(score(13L, 3L)))
# CHECK-NEXT: [1] 39
print(suppressWarnings(unclass(structure(13L, class = "modbox") + structure(27L, class = "modbox"))))
# CHECK-NEXT: [1] 40
print(suppressWarnings(score(structure(13L, class = c("tier2", "tier1")), -1L)))
# CHECK-NEXT: [1] -103
print(suppressWarnings(score(structure(13L, class = "tier1"), -1L)))
# CHECK-NEXT: [1] -3
print(suppressWarnings(score(13L, -1L)))
# CHECK-NEXT: [1] -13
print(suppressWarnings(unclass(structure(13L, class = "modbox") + structure(-9L, class = "modbox"))))
# CHECK-NEXT: [1] 4
print(suppressWarnings(score(structure(14L, class = c("tier2", "tier1")), 1L)))
# CHECK-NEXT: [1] 124
print(suppressWarnings(score(structure(14L, class = "tier1"), 1L)))
# CHECK-NEXT: [1] 24
print(suppressWarnings(score(14L, 1L)))
# CHECK-NEXT: [1] 14
print(suppressWarnings(unclass(structure(14L, class = "modbox") + structure(9L, class = "modbox"))))
# CHECK-NEXT: [1] 23
print(suppressWarnings(score(structure(14L, class = c("tier2", "tier1")), 2L)))
# CHECK-NEXT: [1] 238
print(suppressWarnings(score(structure(14L, class = "tier1"), 2L)))
# CHECK-NEXT: [1] 38
print(suppressWarnings(score(14L, 2L)))
# CHECK-NEXT: [1] 28
print(suppressWarnings(unclass(structure(14L, class = "modbox") + structure(18L, class = "modbox"))))
# CHECK-NEXT: [1] 32
print(suppressWarnings(score(structure(14L, class = c("tier2", "tier1")), 3L)))
# CHECK-NEXT: [1] 352
print(suppressWarnings(score(structure(14L, class = "tier1"), 3L)))
# CHECK-NEXT: [1] 52
print(suppressWarnings(score(14L, 3L)))
# CHECK-NEXT: [1] 42
print(suppressWarnings(unclass(structure(14L, class = "modbox") + structure(27L, class = "modbox"))))
# CHECK-NEXT: [1] 41
print(suppressWarnings(score(structure(14L, class = c("tier2", "tier1")), -1L)))
# CHECK-NEXT: [1] -104
print(suppressWarnings(score(structure(14L, class = "tier1"), -1L)))
# CHECK-NEXT: [1] -4
print(suppressWarnings(score(14L, -1L)))
# CHECK-NEXT: [1] -14
print(suppressWarnings(unclass(structure(14L, class = "modbox") + structure(-9L, class = "modbox"))))
# CHECK-NEXT: [1] 5
print(suppressWarnings(score(structure(15L, class = c("tier2", "tier1")), 1L)))
# CHECK-NEXT: [1] 125
print(suppressWarnings(score(structure(15L, class = "tier1"), 1L)))
# CHECK-NEXT: [1] 25
print(suppressWarnings(score(15L, 1L)))
# CHECK-NEXT: [1] 15
print(suppressWarnings(unclass(structure(15L, class = "modbox") + structure(9L, class = "modbox"))))
# CHECK-NEXT: [1] 24
print(suppressWarnings(score(structure(15L, class = c("tier2", "tier1")), 2L)))
# CHECK-NEXT: [1] 240
print(suppressWarnings(score(structure(15L, class = "tier1"), 2L)))
# CHECK-NEXT: [1] 40
print(suppressWarnings(score(15L, 2L)))
# CHECK-NEXT: [1] 30
print(suppressWarnings(unclass(structure(15L, class = "modbox") + structure(18L, class = "modbox"))))
# CHECK-NEXT: [1] 33
print(suppressWarnings(score(structure(15L, class = c("tier2", "tier1")), 3L)))
# CHECK-NEXT: [1] 355
print(suppressWarnings(score(structure(15L, class = "tier1"), 3L)))
# CHECK-NEXT: [1] 55
print(suppressWarnings(score(15L, 3L)))
# CHECK-NEXT: [1] 45
print(suppressWarnings(unclass(structure(15L, class = "modbox") + structure(27L, class = "modbox"))))
# CHECK-NEXT: [1] 42
print(suppressWarnings(score(structure(15L, class = c("tier2", "tier1")), -1L)))
# CHECK-NEXT: [1] -105
print(suppressWarnings(score(structure(15L, class = "tier1"), -1L)))
# CHECK-NEXT: [1] -5
print(suppressWarnings(score(15L, -1L)))
# CHECK-NEXT: [1] -15
print(suppressWarnings(unclass(structure(15L, class = "modbox") + structure(-9L, class = "modbox"))))
# CHECK-NEXT: [1] 6
print(suppressWarnings(score(structure(16L, class = c("tier2", "tier1")), 1L)))
# CHECK-NEXT: [1] 126
print(suppressWarnings(score(structure(16L, class = "tier1"), 1L)))
# CHECK-NEXT: [1] 26
print(suppressWarnings(score(16L, 1L)))
# CHECK-NEXT: [1] 16
print(suppressWarnings(unclass(structure(16L, class = "modbox") + structure(9L, class = "modbox"))))
# CHECK-NEXT: [1] 25
print(suppressWarnings(score(structure(16L, class = c("tier2", "tier1")), 2L)))
# CHECK-NEXT: [1] 242
print(suppressWarnings(score(structure(16L, class = "tier1"), 2L)))
# CHECK-NEXT: [1] 42
print(suppressWarnings(score(16L, 2L)))
# CHECK-NEXT: [1] 32
print(suppressWarnings(unclass(structure(16L, class = "modbox") + structure(18L, class = "modbox"))))
# CHECK-NEXT: [1] 34
print(suppressWarnings(score(structure(16L, class = c("tier2", "tier1")), 3L)))
# CHECK-NEXT: [1] 358
print(suppressWarnings(score(structure(16L, class = "tier1"), 3L)))
# CHECK-NEXT: [1] 58
print(suppressWarnings(score(16L, 3L)))
# CHECK-NEXT: [1] 48
print(suppressWarnings(unclass(structure(16L, class = "modbox") + structure(27L, class = "modbox"))))
# CHECK-NEXT: [1] 43
print(suppressWarnings(score(structure(16L, class = c("tier2", "tier1")), -1L)))
# CHECK-NEXT: [1] -106
print(suppressWarnings(score(structure(16L, class = "tier1"), -1L)))
# CHECK-NEXT: [1] -6
print(suppressWarnings(score(16L, -1L)))
# CHECK-NEXT: [1] -16
print(suppressWarnings(unclass(structure(16L, class = "modbox") + structure(-9L, class = "modbox"))))
# CHECK-NEXT: [1] 7
print(suppressWarnings(score(structure(17L, class = c("tier2", "tier1")), 1L)))
# CHECK-NEXT: [1] 127
print(suppressWarnings(score(structure(17L, class = "tier1"), 1L)))
# CHECK-NEXT: [1] 27
print(suppressWarnings(score(17L, 1L)))
# CHECK-NEXT: [1] 17
print(suppressWarnings(unclass(structure(17L, class = "modbox") + structure(9L, class = "modbox"))))
# CHECK-NEXT: [1] 26
print(suppressWarnings(score(structure(17L, class = c("tier2", "tier1")), 2L)))
# CHECK-NEXT: [1] 244
print(suppressWarnings(score(structure(17L, class = "tier1"), 2L)))
# CHECK-NEXT: [1] 44
print(suppressWarnings(score(17L, 2L)))
# CHECK-NEXT: [1] 34
print(suppressWarnings(unclass(structure(17L, class = "modbox") + structure(18L, class = "modbox"))))
# CHECK-NEXT: [1] 35
print(suppressWarnings(score(structure(17L, class = c("tier2", "tier1")), 3L)))
# CHECK-NEXT: [1] 361
print(suppressWarnings(score(structure(17L, class = "tier1"), 3L)))
# CHECK-NEXT: [1] 61
print(suppressWarnings(score(17L, 3L)))
# CHECK-NEXT: [1] 51
print(suppressWarnings(unclass(structure(17L, class = "modbox") + structure(27L, class = "modbox"))))
# CHECK-NEXT: [1] 44
print(suppressWarnings(score(structure(17L, class = c("tier2", "tier1")), -1L)))
# CHECK-NEXT: [1] -107
print(suppressWarnings(score(structure(17L, class = "tier1"), -1L)))
# CHECK-NEXT: [1] -7
print(suppressWarnings(score(17L, -1L)))
# CHECK-NEXT: [1] -17
print(suppressWarnings(unclass(structure(17L, class = "modbox") + structure(-9L, class = "modbox"))))
# CHECK-NEXT: [1] 8
print(suppressWarnings(score(structure(18L, class = c("tier2", "tier1")), 1L)))
# CHECK-NEXT: [1] 128
print(suppressWarnings(score(structure(18L, class = "tier1"), 1L)))
# CHECK-NEXT: [1] 28
print(suppressWarnings(score(18L, 1L)))
# CHECK-NEXT: [1] 18
print(suppressWarnings(unclass(structure(18L, class = "modbox") + structure(9L, class = "modbox"))))
# CHECK-NEXT: [1] 27
print(suppressWarnings(score(structure(18L, class = c("tier2", "tier1")), 2L)))
# CHECK-NEXT: [1] 246
print(suppressWarnings(score(structure(18L, class = "tier1"), 2L)))
# CHECK-NEXT: [1] 46
print(suppressWarnings(score(18L, 2L)))
# CHECK-NEXT: [1] 36
print(suppressWarnings(unclass(structure(18L, class = "modbox") + structure(18L, class = "modbox"))))
# CHECK-NEXT: [1] 36
print(suppressWarnings(score(structure(18L, class = c("tier2", "tier1")), 3L)))
# CHECK-NEXT: [1] 364
print(suppressWarnings(score(structure(18L, class = "tier1"), 3L)))
# CHECK-NEXT: [1] 64
print(suppressWarnings(score(18L, 3L)))
# CHECK-NEXT: [1] 54
print(suppressWarnings(unclass(structure(18L, class = "modbox") + structure(27L, class = "modbox"))))
# CHECK-NEXT: [1] 45
print(suppressWarnings(score(structure(18L, class = c("tier2", "tier1")), -1L)))
# CHECK-NEXT: [1] -108
print(suppressWarnings(score(structure(18L, class = "tier1"), -1L)))
# CHECK-NEXT: [1] -8
print(suppressWarnings(score(18L, -1L)))
# CHECK-NEXT: [1] -18
print(suppressWarnings(unclass(structure(18L, class = "modbox") + structure(-9L, class = "modbox"))))
# CHECK-NEXT: [1] 9
print(suppressWarnings(score(structure(19L, class = c("tier2", "tier1")), 1L)))
# CHECK-NEXT: [1] 129
print(suppressWarnings(score(structure(19L, class = "tier1"), 1L)))
# CHECK-NEXT: [1] 29
print(suppressWarnings(score(19L, 1L)))
# CHECK-NEXT: [1] 19
print(suppressWarnings(unclass(structure(19L, class = "modbox") + structure(9L, class = "modbox"))))
# CHECK-NEXT: [1] 28
print(suppressWarnings(score(structure(19L, class = c("tier2", "tier1")), 2L)))
# CHECK-NEXT: [1] 248
print(suppressWarnings(score(structure(19L, class = "tier1"), 2L)))
# CHECK-NEXT: [1] 48
print(suppressWarnings(score(19L, 2L)))
# CHECK-NEXT: [1] 38
print(suppressWarnings(unclass(structure(19L, class = "modbox") + structure(18L, class = "modbox"))))
# CHECK-NEXT: [1] 37
print(suppressWarnings(score(structure(19L, class = c("tier2", "tier1")), 3L)))
# CHECK-NEXT: [1] 367
print(suppressWarnings(score(structure(19L, class = "tier1"), 3L)))
# CHECK-NEXT: [1] 67
print(suppressWarnings(score(19L, 3L)))
# CHECK-NEXT: [1] 57
print(suppressWarnings(unclass(structure(19L, class = "modbox") + structure(27L, class = "modbox"))))
# CHECK-NEXT: [1] 46
print(suppressWarnings(score(structure(19L, class = c("tier2", "tier1")), -1L)))
# CHECK-NEXT: [1] -109
print(suppressWarnings(score(structure(19L, class = "tier1"), -1L)))
# CHECK-NEXT: [1] -9
print(suppressWarnings(score(19L, -1L)))
# CHECK-NEXT: [1] -19
print(suppressWarnings(unclass(structure(19L, class = "modbox") + structure(-9L, class = "modbox"))))
# CHECK-NEXT: [1] 10
print(suppressWarnings(score(structure(20L, class = c("tier2", "tier1")), 1L)))
# CHECK-NEXT: [1] 130
print(suppressWarnings(score(structure(20L, class = "tier1"), 1L)))
# CHECK-NEXT: [1] 30
print(suppressWarnings(score(20L, 1L)))
# CHECK-NEXT: [1] 20
print(suppressWarnings(unclass(structure(20L, class = "modbox") + structure(9L, class = "modbox"))))
# CHECK-NEXT: [1] 29
print(suppressWarnings(score(structure(20L, class = c("tier2", "tier1")), 2L)))
# CHECK-NEXT: [1] 250
print(suppressWarnings(score(structure(20L, class = "tier1"), 2L)))
# CHECK-NEXT: [1] 50
print(suppressWarnings(score(20L, 2L)))
# CHECK-NEXT: [1] 40
print(suppressWarnings(unclass(structure(20L, class = "modbox") + structure(18L, class = "modbox"))))
# CHECK-NEXT: [1] 38
print(suppressWarnings(score(structure(20L, class = c("tier2", "tier1")), 3L)))
# CHECK-NEXT: [1] 370
print(suppressWarnings(score(structure(20L, class = "tier1"), 3L)))
# CHECK-NEXT: [1] 70
print(suppressWarnings(score(20L, 3L)))
# CHECK-NEXT: [1] 60
print(suppressWarnings(unclass(structure(20L, class = "modbox") + structure(27L, class = "modbox"))))
# CHECK-NEXT: [1] 47
print(suppressWarnings(score(structure(20L, class = c("tier2", "tier1")), -1L)))
# CHECK-NEXT: [1] -110
print(suppressWarnings(score(structure(20L, class = "tier1"), -1L)))
# CHECK-NEXT: [1] -10
print(suppressWarnings(score(20L, -1L)))
# CHECK-NEXT: [1] -20
print(suppressWarnings(unclass(structure(20L, class = "modbox") + structure(-9L, class = "modbox"))))
# CHECK-NEXT: [1] 11
print(suppressWarnings(score(structure(21L, class = c("tier2", "tier1")), 1L)))
# CHECK-NEXT: [1] 131
print(suppressWarnings(score(structure(21L, class = "tier1"), 1L)))
# CHECK-NEXT: [1] 31
print(suppressWarnings(score(21L, 1L)))
# CHECK-NEXT: [1] 21
print(suppressWarnings(unclass(structure(21L, class = "modbox") + structure(9L, class = "modbox"))))
# CHECK-NEXT: [1] 30
print(suppressWarnings(score(structure(21L, class = c("tier2", "tier1")), 2L)))
# CHECK-NEXT: [1] 252
print(suppressWarnings(score(structure(21L, class = "tier1"), 2L)))
# CHECK-NEXT: [1] 52
print(suppressWarnings(score(21L, 2L)))
# CHECK-NEXT: [1] 42
print(suppressWarnings(unclass(structure(21L, class = "modbox") + structure(18L, class = "modbox"))))
# CHECK-NEXT: [1] 39
print(suppressWarnings(score(structure(21L, class = c("tier2", "tier1")), 3L)))
# CHECK-NEXT: [1] 373
print(suppressWarnings(score(structure(21L, class = "tier1"), 3L)))
# CHECK-NEXT: [1] 73
print(suppressWarnings(score(21L, 3L)))
# CHECK-NEXT: [1] 63
print(suppressWarnings(unclass(structure(21L, class = "modbox") + structure(27L, class = "modbox"))))
# CHECK-NEXT: [1] 48
print(suppressWarnings(score(structure(21L, class = c("tier2", "tier1")), -1L)))
# CHECK-NEXT: [1] -111
print(suppressWarnings(score(structure(21L, class = "tier1"), -1L)))
# CHECK-NEXT: [1] -11
print(suppressWarnings(score(21L, -1L)))
# CHECK-NEXT: [1] -21
print(suppressWarnings(unclass(structure(21L, class = "modbox") + structure(-9L, class = "modbox"))))
# CHECK-NEXT: [1] 12
print(suppressWarnings(score(structure(22L, class = c("tier2", "tier1")), 1L)))
# CHECK-NEXT: [1] 132
print(suppressWarnings(score(structure(22L, class = "tier1"), 1L)))
# CHECK-NEXT: [1] 32
print(suppressWarnings(score(22L, 1L)))
# CHECK-NEXT: [1] 22
print(suppressWarnings(unclass(structure(22L, class = "modbox") + structure(9L, class = "modbox"))))
# CHECK-NEXT: [1] 31
print(suppressWarnings(score(structure(22L, class = c("tier2", "tier1")), 2L)))
# CHECK-NEXT: [1] 254
print(suppressWarnings(score(structure(22L, class = "tier1"), 2L)))
# CHECK-NEXT: [1] 54
print(suppressWarnings(score(22L, 2L)))
# CHECK-NEXT: [1] 44
print(suppressWarnings(unclass(structure(22L, class = "modbox") + structure(18L, class = "modbox"))))
# CHECK-NEXT: [1] 40
print(suppressWarnings(score(structure(22L, class = c("tier2", "tier1")), 3L)))
# CHECK-NEXT: [1] 376
print(suppressWarnings(score(structure(22L, class = "tier1"), 3L)))
# CHECK-NEXT: [1] 76
print(suppressWarnings(score(22L, 3L)))
# CHECK-NEXT: [1] 66
print(suppressWarnings(unclass(structure(22L, class = "modbox") + structure(27L, class = "modbox"))))
# CHECK-NEXT: [1] 49
print(suppressWarnings(score(structure(22L, class = c("tier2", "tier1")), -1L)))
# CHECK-NEXT: [1] -112
print(suppressWarnings(score(structure(22L, class = "tier1"), -1L)))
# CHECK-NEXT: [1] -12
print(suppressWarnings(score(22L, -1L)))
# CHECK-NEXT: [1] -22
print(suppressWarnings(unclass(structure(22L, class = "modbox") + structure(-9L, class = "modbox"))))
# CHECK-NEXT: [1] 13
print(suppressWarnings(score(structure(23L, class = c("tier2", "tier1")), 1L)))
# CHECK-NEXT: [1] 133
print(suppressWarnings(score(structure(23L, class = "tier1"), 1L)))
# CHECK-NEXT: [1] 33
print(suppressWarnings(score(23L, 1L)))
# CHECK-NEXT: [1] 23
print(suppressWarnings(unclass(structure(23L, class = "modbox") + structure(9L, class = "modbox"))))
# CHECK-NEXT: [1] 32
print(suppressWarnings(score(structure(23L, class = c("tier2", "tier1")), 2L)))
# CHECK-NEXT: [1] 256
print(suppressWarnings(score(structure(23L, class = "tier1"), 2L)))
# CHECK-NEXT: [1] 56
print(suppressWarnings(score(23L, 2L)))
# CHECK-NEXT: [1] 46
print(suppressWarnings(unclass(structure(23L, class = "modbox") + structure(18L, class = "modbox"))))
# CHECK-NEXT: [1] 41
print(suppressWarnings(score(structure(23L, class = c("tier2", "tier1")), 3L)))
# CHECK-NEXT: [1] 379
print(suppressWarnings(score(structure(23L, class = "tier1"), 3L)))
# CHECK-NEXT: [1] 79
print(suppressWarnings(score(23L, 3L)))
# CHECK-NEXT: [1] 69
print(suppressWarnings(unclass(structure(23L, class = "modbox") + structure(27L, class = "modbox"))))
# CHECK-NEXT: [1] 50
print(suppressWarnings(score(structure(23L, class = c("tier2", "tier1")), -1L)))
# CHECK-NEXT: [1] -113
print(suppressWarnings(score(structure(23L, class = "tier1"), -1L)))
# CHECK-NEXT: [1] -13
print(suppressWarnings(score(23L, -1L)))
# CHECK-NEXT: [1] -23
print(suppressWarnings(unclass(structure(23L, class = "modbox") + structure(-9L, class = "modbox"))))
# CHECK-NEXT: [1] 14
print(suppressWarnings(score(structure(24L, class = c("tier2", "tier1")), 1L)))
# CHECK-NEXT: [1] 134
print(suppressWarnings(score(structure(24L, class = "tier1"), 1L)))
# CHECK-NEXT: [1] 34
print(suppressWarnings(score(24L, 1L)))
# CHECK-NEXT: [1] 24
print(suppressWarnings(unclass(structure(24L, class = "modbox") + structure(9L, class = "modbox"))))
# CHECK-NEXT: [1] 33
print(suppressWarnings(score(structure(24L, class = c("tier2", "tier1")), 2L)))
# CHECK-NEXT: [1] 258
print(suppressWarnings(score(structure(24L, class = "tier1"), 2L)))
# CHECK-NEXT: [1] 58
print(suppressWarnings(score(24L, 2L)))
# CHECK-NEXT: [1] 48
print(suppressWarnings(unclass(structure(24L, class = "modbox") + structure(18L, class = "modbox"))))
# CHECK-NEXT: [1] 42
print(suppressWarnings(score(structure(24L, class = c("tier2", "tier1")), 3L)))
# CHECK-NEXT: [1] 382
print(suppressWarnings(score(structure(24L, class = "tier1"), 3L)))
# CHECK-NEXT: [1] 82
print(suppressWarnings(score(24L, 3L)))
# CHECK-NEXT: [1] 72
print(suppressWarnings(unclass(structure(24L, class = "modbox") + structure(27L, class = "modbox"))))
# CHECK-NEXT: [1] 51
print(suppressWarnings(score(structure(24L, class = c("tier2", "tier1")), -1L)))
# CHECK-NEXT: [1] -114
print(suppressWarnings(score(structure(24L, class = "tier1"), -1L)))
# CHECK-NEXT: [1] -14
print(suppressWarnings(score(24L, -1L)))
# CHECK-NEXT: [1] -24
print(suppressWarnings(unclass(structure(24L, class = "modbox") + structure(-9L, class = "modbox"))))
# CHECK-NEXT: [1] 15
print(suppressWarnings(score(structure(25L, class = c("tier2", "tier1")), 1L)))
# CHECK-NEXT: [1] 135
print(suppressWarnings(score(structure(25L, class = "tier1"), 1L)))
# CHECK-NEXT: [1] 35
print(suppressWarnings(score(25L, 1L)))
# CHECK-NEXT: [1] 25
print(suppressWarnings(unclass(structure(25L, class = "modbox") + structure(9L, class = "modbox"))))
# CHECK-NEXT: [1] 34
print(suppressWarnings(score(structure(25L, class = c("tier2", "tier1")), 2L)))
# CHECK-NEXT: [1] 260
print(suppressWarnings(score(structure(25L, class = "tier1"), 2L)))
# CHECK-NEXT: [1] 60
print(suppressWarnings(score(25L, 2L)))
# CHECK-NEXT: [1] 50
print(suppressWarnings(unclass(structure(25L, class = "modbox") + structure(18L, class = "modbox"))))
# CHECK-NEXT: [1] 43
print(suppressWarnings(score(structure(25L, class = c("tier2", "tier1")), 3L)))
# CHECK-NEXT: [1] 385
print(suppressWarnings(score(structure(25L, class = "tier1"), 3L)))
# CHECK-NEXT: [1] 85
print(suppressWarnings(score(25L, 3L)))
# CHECK-NEXT: [1] 75
print(suppressWarnings(unclass(structure(25L, class = "modbox") + structure(27L, class = "modbox"))))
# CHECK-NEXT: [1] 52
print(suppressWarnings(score(structure(25L, class = c("tier2", "tier1")), -1L)))
# CHECK-NEXT: [1] -115
print(suppressWarnings(score(structure(25L, class = "tier1"), -1L)))
# CHECK-NEXT: [1] -15
print(suppressWarnings(score(25L, -1L)))
# CHECK-NEXT: [1] -25
print(suppressWarnings(unclass(structure(25L, class = "modbox") + structure(-9L, class = "modbox"))))
# CHECK-NEXT: [1] 16
print(suppressWarnings(score(structure(26L, class = c("tier2", "tier1")), 1L)))
# CHECK-NEXT: [1] 136
print(suppressWarnings(score(structure(26L, class = "tier1"), 1L)))
# CHECK-NEXT: [1] 36
print(suppressWarnings(score(26L, 1L)))
# CHECK-NEXT: [1] 26
print(suppressWarnings(unclass(structure(26L, class = "modbox") + structure(9L, class = "modbox"))))
# CHECK-NEXT: [1] 35
print(suppressWarnings(score(structure(26L, class = c("tier2", "tier1")), 2L)))
# CHECK-NEXT: [1] 262
print(suppressWarnings(score(structure(26L, class = "tier1"), 2L)))
# CHECK-NEXT: [1] 62
print(suppressWarnings(score(26L, 2L)))
# CHECK-NEXT: [1] 52
print(suppressWarnings(unclass(structure(26L, class = "modbox") + structure(18L, class = "modbox"))))
# CHECK-NEXT: [1] 44
print(suppressWarnings(score(structure(26L, class = c("tier2", "tier1")), 3L)))
# CHECK-NEXT: [1] 388
print(suppressWarnings(score(structure(26L, class = "tier1"), 3L)))
# CHECK-NEXT: [1] 88
print(suppressWarnings(score(26L, 3L)))
# CHECK-NEXT: [1] 78
print(suppressWarnings(unclass(structure(26L, class = "modbox") + structure(27L, class = "modbox"))))
# CHECK-NEXT: [1] 53
print(suppressWarnings(score(structure(26L, class = c("tier2", "tier1")), -1L)))
# CHECK-NEXT: [1] -116
print(suppressWarnings(score(structure(26L, class = "tier1"), -1L)))
# CHECK-NEXT: [1] -16
print(suppressWarnings(score(26L, -1L)))
# CHECK-NEXT: [1] -26
print(suppressWarnings(unclass(structure(26L, class = "modbox") + structure(-9L, class = "modbox"))))
# CHECK-NEXT: [1] 17
print(suppressWarnings(score(structure(27L, class = c("tier2", "tier1")), 1L)))
# CHECK-NEXT: [1] 137
print(suppressWarnings(score(structure(27L, class = "tier1"), 1L)))
# CHECK-NEXT: [1] 37
print(suppressWarnings(score(27L, 1L)))
# CHECK-NEXT: [1] 27
print(suppressWarnings(unclass(structure(27L, class = "modbox") + structure(9L, class = "modbox"))))
# CHECK-NEXT: [1] 36
print(suppressWarnings(score(structure(27L, class = c("tier2", "tier1")), 2L)))
# CHECK-NEXT: [1] 264
print(suppressWarnings(score(structure(27L, class = "tier1"), 2L)))
# CHECK-NEXT: [1] 64
print(suppressWarnings(score(27L, 2L)))
# CHECK-NEXT: [1] 54
print(suppressWarnings(unclass(structure(27L, class = "modbox") + structure(18L, class = "modbox"))))
# CHECK-NEXT: [1] 45
print(suppressWarnings(score(structure(27L, class = c("tier2", "tier1")), 3L)))
# CHECK-NEXT: [1] 391
print(suppressWarnings(score(structure(27L, class = "tier1"), 3L)))
# CHECK-NEXT: [1] 91
print(suppressWarnings(score(27L, 3L)))
# CHECK-NEXT: [1] 81
print(suppressWarnings(unclass(structure(27L, class = "modbox") + structure(27L, class = "modbox"))))
# CHECK-NEXT: [1] 54
print(suppressWarnings(score(structure(27L, class = c("tier2", "tier1")), -1L)))
# CHECK-NEXT: [1] -117
print(suppressWarnings(score(structure(27L, class = "tier1"), -1L)))
# CHECK-NEXT: [1] -17
print(suppressWarnings(score(27L, -1L)))
# CHECK-NEXT: [1] -27
print(suppressWarnings(unclass(structure(27L, class = "modbox") + structure(-9L, class = "modbox"))))
# CHECK-NEXT: [1] 18
print(suppressWarnings(score(structure(28L, class = c("tier2", "tier1")), 1L)))
# CHECK-NEXT: [1] 138
print(suppressWarnings(score(structure(28L, class = "tier1"), 1L)))
# CHECK-NEXT: [1] 38
print(suppressWarnings(score(28L, 1L)))
# CHECK-NEXT: [1] 28
print(suppressWarnings(unclass(structure(28L, class = "modbox") + structure(9L, class = "modbox"))))
# CHECK-NEXT: [1] 37
print(suppressWarnings(score(structure(28L, class = c("tier2", "tier1")), 2L)))
# CHECK-NEXT: [1] 266
print(suppressWarnings(score(structure(28L, class = "tier1"), 2L)))
# CHECK-NEXT: [1] 66
print(suppressWarnings(score(28L, 2L)))
# CHECK-NEXT: [1] 56
print(suppressWarnings(unclass(structure(28L, class = "modbox") + structure(18L, class = "modbox"))))
# CHECK-NEXT: [1] 46
print(suppressWarnings(score(structure(28L, class = c("tier2", "tier1")), 3L)))
# CHECK-NEXT: [1] 394
print(suppressWarnings(score(structure(28L, class = "tier1"), 3L)))
# CHECK-NEXT: [1] 94
print(suppressWarnings(score(28L, 3L)))
# CHECK-NEXT: [1] 84
print(suppressWarnings(unclass(structure(28L, class = "modbox") + structure(27L, class = "modbox"))))
# CHECK-NEXT: [1] 55
print(suppressWarnings(score(structure(28L, class = c("tier2", "tier1")), -1L)))
# CHECK-NEXT: [1] -118
print(suppressWarnings(score(structure(28L, class = "tier1"), -1L)))
# CHECK-NEXT: [1] -18
print(suppressWarnings(score(28L, -1L)))
# CHECK-NEXT: [1] -28
print(suppressWarnings(unclass(structure(28L, class = "modbox") + structure(-9L, class = "modbox"))))
# CHECK-NEXT: [1] 19
print(suppressWarnings(score(structure(29L, class = c("tier2", "tier1")), 1L)))
# CHECK-NEXT: [1] 139
print(suppressWarnings(score(structure(29L, class = "tier1"), 1L)))
# CHECK-NEXT: [1] 39
print(suppressWarnings(score(29L, 1L)))
# CHECK-NEXT: [1] 29
print(suppressWarnings(unclass(structure(29L, class = "modbox") + structure(9L, class = "modbox"))))
# CHECK-NEXT: [1] 38
print(suppressWarnings(score(structure(29L, class = c("tier2", "tier1")), 2L)))
# CHECK-NEXT: [1] 268
print(suppressWarnings(score(structure(29L, class = "tier1"), 2L)))
# CHECK-NEXT: [1] 68
print(suppressWarnings(score(29L, 2L)))
# CHECK-NEXT: [1] 58
print(suppressWarnings(unclass(structure(29L, class = "modbox") + structure(18L, class = "modbox"))))
# CHECK-NEXT: [1] 47
print(suppressWarnings(score(structure(29L, class = c("tier2", "tier1")), 3L)))
# CHECK-NEXT: [1] 397
print(suppressWarnings(score(structure(29L, class = "tier1"), 3L)))
# CHECK-NEXT: [1] 97
print(suppressWarnings(score(29L, 3L)))
# CHECK-NEXT: [1] 87
print(suppressWarnings(unclass(structure(29L, class = "modbox") + structure(27L, class = "modbox"))))
# CHECK-NEXT: [1] 56
print(suppressWarnings(score(structure(29L, class = c("tier2", "tier1")), -1L)))
# CHECK-NEXT: [1] -119
print(suppressWarnings(score(structure(29L, class = "tier1"), -1L)))
# CHECK-NEXT: [1] -19
print(suppressWarnings(score(29L, -1L)))
# CHECK-NEXT: [1] -29
print(suppressWarnings(unclass(structure(29L, class = "modbox") + structure(-9L, class = "modbox"))))
# CHECK-NEXT: [1] 20
print(suppressWarnings(score(structure(30L, class = c("tier2", "tier1")), 1L)))
# CHECK-NEXT: [1] 140
print(suppressWarnings(score(structure(30L, class = "tier1"), 1L)))
# CHECK-NEXT: [1] 40
print(suppressWarnings(score(30L, 1L)))
# CHECK-NEXT: [1] 30
print(suppressWarnings(unclass(structure(30L, class = "modbox") + structure(9L, class = "modbox"))))
# CHECK-NEXT: [1] 39
print(suppressWarnings(score(structure(30L, class = c("tier2", "tier1")), 2L)))
# CHECK-NEXT: [1] 270
print(suppressWarnings(score(structure(30L, class = "tier1"), 2L)))
# CHECK-NEXT: [1] 70
print(suppressWarnings(score(30L, 2L)))
# CHECK-NEXT: [1] 60
print(suppressWarnings(unclass(structure(30L, class = "modbox") + structure(18L, class = "modbox"))))
# CHECK-NEXT: [1] 48
print(suppressWarnings(score(structure(30L, class = c("tier2", "tier1")), 3L)))
# CHECK-NEXT: [1] 400
print(suppressWarnings(score(structure(30L, class = "tier1"), 3L)))
# CHECK-NEXT: [1] 100
print(suppressWarnings(score(30L, 3L)))
# CHECK-NEXT: [1] 90
print(suppressWarnings(unclass(structure(30L, class = "modbox") + structure(27L, class = "modbox"))))
# CHECK-NEXT: [1] 57
print(suppressWarnings(score(structure(30L, class = c("tier2", "tier1")), -1L)))
# CHECK-NEXT: [1] -120
print(suppressWarnings(score(structure(30L, class = "tier1"), -1L)))
# CHECK-NEXT: [1] -20
print(suppressWarnings(score(30L, -1L)))
# CHECK-NEXT: [1] -30
print(suppressWarnings(unclass(structure(30L, class = "modbox") + structure(-9L, class = "modbox"))))
# CHECK-NEXT: [1] 21
print(suppressWarnings(score(structure(31L, class = c("tier2", "tier1")), 1L)))
# CHECK-NEXT: [1] 141
print(suppressWarnings(score(structure(31L, class = "tier1"), 1L)))
# CHECK-NEXT: [1] 41
print(suppressWarnings(score(31L, 1L)))
# CHECK-NEXT: [1] 31
print(suppressWarnings(unclass(structure(31L, class = "modbox") + structure(9L, class = "modbox"))))
# CHECK-NEXT: [1] 40
print(suppressWarnings(score(structure(31L, class = c("tier2", "tier1")), 2L)))
# CHECK-NEXT: [1] 272
print(suppressWarnings(score(structure(31L, class = "tier1"), 2L)))
# CHECK-NEXT: [1] 72
print(suppressWarnings(score(31L, 2L)))
# CHECK-NEXT: [1] 62
print(suppressWarnings(unclass(structure(31L, class = "modbox") + structure(18L, class = "modbox"))))
# CHECK-NEXT: [1] 49
print(suppressWarnings(score(structure(31L, class = c("tier2", "tier1")), 3L)))
# CHECK-NEXT: [1] 403
print(suppressWarnings(score(structure(31L, class = "tier1"), 3L)))
# CHECK-NEXT: [1] 103
print(suppressWarnings(score(31L, 3L)))
# CHECK-NEXT: [1] 93
print(suppressWarnings(unclass(structure(31L, class = "modbox") + structure(27L, class = "modbox"))))
# CHECK-NEXT: [1] 58
print(suppressWarnings(score(structure(31L, class = c("tier2", "tier1")), -1L)))
# CHECK-NEXT: [1] -121
print(suppressWarnings(score(structure(31L, class = "tier1"), -1L)))
# CHECK-NEXT: [1] -21
print(suppressWarnings(score(31L, -1L)))
# CHECK-NEXT: [1] -31
print(suppressWarnings(unclass(structure(31L, class = "modbox") + structure(-9L, class = "modbox"))))
# CHECK-NEXT: [1] 22
print(suppressWarnings(score(structure(32L, class = c("tier2", "tier1")), 1L)))
# CHECK-NEXT: [1] 142
print(suppressWarnings(score(structure(32L, class = "tier1"), 1L)))
# CHECK-NEXT: [1] 42
print(suppressWarnings(score(32L, 1L)))
# CHECK-NEXT: [1] 32
print(suppressWarnings(unclass(structure(32L, class = "modbox") + structure(9L, class = "modbox"))))
# CHECK-NEXT: [1] 41
print(suppressWarnings(score(structure(32L, class = c("tier2", "tier1")), 2L)))
# CHECK-NEXT: [1] 274
print(suppressWarnings(score(structure(32L, class = "tier1"), 2L)))
# CHECK-NEXT: [1] 74
print(suppressWarnings(score(32L, 2L)))
# CHECK-NEXT: [1] 64
print(suppressWarnings(unclass(structure(32L, class = "modbox") + structure(18L, class = "modbox"))))
# CHECK-NEXT: [1] 50
print(suppressWarnings(score(structure(32L, class = c("tier2", "tier1")), 3L)))
# CHECK-NEXT: [1] 406
print(suppressWarnings(score(structure(32L, class = "tier1"), 3L)))
# CHECK-NEXT: [1] 106
print(suppressWarnings(score(32L, 3L)))
# CHECK-NEXT: [1] 96
print(suppressWarnings(unclass(structure(32L, class = "modbox") + structure(27L, class = "modbox"))))
# CHECK-NEXT: [1] 59
print(suppressWarnings(score(structure(32L, class = c("tier2", "tier1")), -1L)))
# CHECK-NEXT: [1] -122
print(suppressWarnings(score(structure(32L, class = "tier1"), -1L)))
# CHECK-NEXT: [1] -22
print(suppressWarnings(score(32L, -1L)))
# CHECK-NEXT: [1] -32
print(suppressWarnings(unclass(structure(32L, class = "modbox") + structure(-9L, class = "modbox"))))
# CHECK-NEXT: [1] 23
print(suppressWarnings(score(structure(33L, class = c("tier2", "tier1")), 1L)))
# CHECK-NEXT: [1] 143
print(suppressWarnings(score(structure(33L, class = "tier1"), 1L)))
# CHECK-NEXT: [1] 43
print(suppressWarnings(score(33L, 1L)))
# CHECK-NEXT: [1] 33
print(suppressWarnings(unclass(structure(33L, class = "modbox") + structure(9L, class = "modbox"))))
# CHECK-NEXT: [1] 42
print(suppressWarnings(score(structure(33L, class = c("tier2", "tier1")), 2L)))
# CHECK-NEXT: [1] 276
print(suppressWarnings(score(structure(33L, class = "tier1"), 2L)))
# CHECK-NEXT: [1] 76
print(suppressWarnings(score(33L, 2L)))
# CHECK-NEXT: [1] 66
print(suppressWarnings(unclass(structure(33L, class = "modbox") + structure(18L, class = "modbox"))))
# CHECK-NEXT: [1] 51
print(suppressWarnings(score(structure(33L, class = c("tier2", "tier1")), 3L)))
# CHECK-NEXT: [1] 409
print(suppressWarnings(score(structure(33L, class = "tier1"), 3L)))
# CHECK-NEXT: [1] 109
print(suppressWarnings(score(33L, 3L)))
# CHECK-NEXT: [1] 99
print(suppressWarnings(unclass(structure(33L, class = "modbox") + structure(27L, class = "modbox"))))
# CHECK-NEXT: [1] 60
print(suppressWarnings(score(structure(33L, class = c("tier2", "tier1")), -1L)))
# CHECK-NEXT: [1] -123
print(suppressWarnings(score(structure(33L, class = "tier1"), -1L)))
# CHECK-NEXT: [1] -23
print(suppressWarnings(score(33L, -1L)))
# CHECK-NEXT: [1] -33
print(suppressWarnings(unclass(structure(33L, class = "modbox") + structure(-9L, class = "modbox"))))
# CHECK-NEXT: [1] 24
print(suppressWarnings(score(structure(34L, class = c("tier2", "tier1")), 1L)))
# CHECK-NEXT: [1] 144
print(suppressWarnings(score(structure(34L, class = "tier1"), 1L)))
# CHECK-NEXT: [1] 44
print(suppressWarnings(score(34L, 1L)))
# CHECK-NEXT: [1] 34
print(suppressWarnings(unclass(structure(34L, class = "modbox") + structure(9L, class = "modbox"))))
# CHECK-NEXT: [1] 43
print(suppressWarnings(score(structure(34L, class = c("tier2", "tier1")), 2L)))
# CHECK-NEXT: [1] 278
print(suppressWarnings(score(structure(34L, class = "tier1"), 2L)))
# CHECK-NEXT: [1] 78
print(suppressWarnings(score(34L, 2L)))
# CHECK-NEXT: [1] 68
print(suppressWarnings(unclass(structure(34L, class = "modbox") + structure(18L, class = "modbox"))))
# CHECK-NEXT: [1] 52
print(suppressWarnings(score(structure(34L, class = c("tier2", "tier1")), 3L)))
# CHECK-NEXT: [1] 412
print(suppressWarnings(score(structure(34L, class = "tier1"), 3L)))
# CHECK-NEXT: [1] 112
print(suppressWarnings(score(34L, 3L)))
# CHECK-NEXT: [1] 102
print(suppressWarnings(unclass(structure(34L, class = "modbox") + structure(27L, class = "modbox"))))
# CHECK-NEXT: [1] 61
print(suppressWarnings(score(structure(34L, class = c("tier2", "tier1")), -1L)))
# CHECK-NEXT: [1] -124
print(suppressWarnings(score(structure(34L, class = "tier1"), -1L)))
# CHECK-NEXT: [1] -24
print(suppressWarnings(score(34L, -1L)))
# CHECK-NEXT: [1] -34
print(suppressWarnings(unclass(structure(34L, class = "modbox") + structure(-9L, class = "modbox"))))
# CHECK-NEXT: [1] 25
print(suppressWarnings(score(structure(35L, class = c("tier2", "tier1")), 1L)))
# CHECK-NEXT: [1] 145
print(suppressWarnings(score(structure(35L, class = "tier1"), 1L)))
# CHECK-NEXT: [1] 45
print(suppressWarnings(score(35L, 1L)))
# CHECK-NEXT: [1] 35
print(suppressWarnings(unclass(structure(35L, class = "modbox") + structure(9L, class = "modbox"))))
# CHECK-NEXT: [1] 44
print(suppressWarnings(score(structure(35L, class = c("tier2", "tier1")), 2L)))
# CHECK-NEXT: [1] 280
print(suppressWarnings(score(structure(35L, class = "tier1"), 2L)))
# CHECK-NEXT: [1] 80
print(suppressWarnings(score(35L, 2L)))
# CHECK-NEXT: [1] 70
print(suppressWarnings(unclass(structure(35L, class = "modbox") + structure(18L, class = "modbox"))))
# CHECK-NEXT: [1] 53
print(suppressWarnings(score(structure(35L, class = c("tier2", "tier1")), 3L)))
# CHECK-NEXT: [1] 415
print(suppressWarnings(score(structure(35L, class = "tier1"), 3L)))
# CHECK-NEXT: [1] 115
print(suppressWarnings(score(35L, 3L)))
# CHECK-NEXT: [1] 105
print(suppressWarnings(unclass(structure(35L, class = "modbox") + structure(27L, class = "modbox"))))
# CHECK-NEXT: [1] 62
print(suppressWarnings(score(structure(35L, class = c("tier2", "tier1")), -1L)))
# CHECK-NEXT: [1] -125
print(suppressWarnings(score(structure(35L, class = "tier1"), -1L)))
# CHECK-NEXT: [1] -25
print(suppressWarnings(score(35L, -1L)))
# CHECK-NEXT: [1] -35
print(suppressWarnings(unclass(structure(35L, class = "modbox") + structure(-9L, class = "modbox"))))
# CHECK-NEXT: [1] 26
print(suppressWarnings(score(structure(36L, class = c("tier2", "tier1")), 1L)))
# CHECK-NEXT: [1] 146
print(suppressWarnings(score(structure(36L, class = "tier1"), 1L)))
# CHECK-NEXT: [1] 46
print(suppressWarnings(score(36L, 1L)))
# CHECK-NEXT: [1] 36
print(suppressWarnings(unclass(structure(36L, class = "modbox") + structure(9L, class = "modbox"))))
# CHECK-NEXT: [1] 45
print(suppressWarnings(score(structure(36L, class = c("tier2", "tier1")), 2L)))
# CHECK-NEXT: [1] 282
print(suppressWarnings(score(structure(36L, class = "tier1"), 2L)))
# CHECK-NEXT: [1] 82
print(suppressWarnings(score(36L, 2L)))
# CHECK-NEXT: [1] 72
print(suppressWarnings(unclass(structure(36L, class = "modbox") + structure(18L, class = "modbox"))))
# CHECK-NEXT: [1] 54
print(suppressWarnings(score(structure(36L, class = c("tier2", "tier1")), 3L)))
# CHECK-NEXT: [1] 418
print(suppressWarnings(score(structure(36L, class = "tier1"), 3L)))
# CHECK-NEXT: [1] 118
print(suppressWarnings(score(36L, 3L)))
# CHECK-NEXT: [1] 108
print(suppressWarnings(unclass(structure(36L, class = "modbox") + structure(27L, class = "modbox"))))
# CHECK-NEXT: [1] 63
print(suppressWarnings(score(structure(36L, class = c("tier2", "tier1")), -1L)))
# CHECK-NEXT: [1] -126
print(suppressWarnings(score(structure(36L, class = "tier1"), -1L)))
# CHECK-NEXT: [1] -26
print(suppressWarnings(score(36L, -1L)))
# CHECK-NEXT: [1] -36
print(suppressWarnings(unclass(structure(36L, class = "modbox") + structure(-9L, class = "modbox"))))
# CHECK-NEXT: [1] 27
print(suppressWarnings(score(structure(37L, class = c("tier2", "tier1")), 1L)))
# CHECK-NEXT: [1] 147
print(suppressWarnings(score(structure(37L, class = "tier1"), 1L)))
# CHECK-NEXT: [1] 47
print(suppressWarnings(score(37L, 1L)))
# CHECK-NEXT: [1] 37
print(suppressWarnings(unclass(structure(37L, class = "modbox") + structure(9L, class = "modbox"))))
# CHECK-NEXT: [1] 46
print(suppressWarnings(score(structure(37L, class = c("tier2", "tier1")), 2L)))
# CHECK-NEXT: [1] 284
print(suppressWarnings(score(structure(37L, class = "tier1"), 2L)))
# CHECK-NEXT: [1] 84
print(suppressWarnings(score(37L, 2L)))
# CHECK-NEXT: [1] 74
print(suppressWarnings(unclass(structure(37L, class = "modbox") + structure(18L, class = "modbox"))))
# CHECK-NEXT: [1] 55
print(suppressWarnings(score(structure(37L, class = c("tier2", "tier1")), 3L)))
# CHECK-NEXT: [1] 421
print(suppressWarnings(score(structure(37L, class = "tier1"), 3L)))
# CHECK-NEXT: [1] 121
print(suppressWarnings(score(37L, 3L)))
# CHECK-NEXT: [1] 111
print(suppressWarnings(unclass(structure(37L, class = "modbox") + structure(27L, class = "modbox"))))
# CHECK-NEXT: [1] 64
print(suppressWarnings(score(structure(37L, class = c("tier2", "tier1")), -1L)))
# CHECK-NEXT: [1] -127
print(suppressWarnings(score(structure(37L, class = "tier1"), -1L)))
# CHECK-NEXT: [1] -27
print(suppressWarnings(score(37L, -1L)))
# CHECK-NEXT: [1] -37
print(suppressWarnings(unclass(structure(37L, class = "modbox") + structure(-9L, class = "modbox"))))
# CHECK-NEXT: [1] 28
print(suppressWarnings(score(structure(38L, class = c("tier2", "tier1")), 1L)))
# CHECK-NEXT: [1] 148
print(suppressWarnings(score(structure(38L, class = "tier1"), 1L)))
# CHECK-NEXT: [1] 48
print(suppressWarnings(score(38L, 1L)))
# CHECK-NEXT: [1] 38
print(suppressWarnings(unclass(structure(38L, class = "modbox") + structure(9L, class = "modbox"))))
# CHECK-NEXT: [1] 47
print(suppressWarnings(score(structure(38L, class = c("tier2", "tier1")), 2L)))
# CHECK-NEXT: [1] 286
print(suppressWarnings(score(structure(38L, class = "tier1"), 2L)))
# CHECK-NEXT: [1] 86
print(suppressWarnings(score(38L, 2L)))
# CHECK-NEXT: [1] 76
print(suppressWarnings(unclass(structure(38L, class = "modbox") + structure(18L, class = "modbox"))))
# CHECK-NEXT: [1] 56
print(suppressWarnings(score(structure(38L, class = c("tier2", "tier1")), 3L)))
# CHECK-NEXT: [1] 424
print(suppressWarnings(score(structure(38L, class = "tier1"), 3L)))
# CHECK-NEXT: [1] 124
print(suppressWarnings(score(38L, 3L)))
# CHECK-NEXT: [1] 114
print(suppressWarnings(unclass(structure(38L, class = "modbox") + structure(27L, class = "modbox"))))
# CHECK-NEXT: [1] 65
print(suppressWarnings(score(structure(38L, class = c("tier2", "tier1")), -1L)))
# CHECK-NEXT: [1] -128
print(suppressWarnings(score(structure(38L, class = "tier1"), -1L)))
# CHECK-NEXT: [1] -28
print(suppressWarnings(score(38L, -1L)))
# CHECK-NEXT: [1] -38
print(suppressWarnings(unclass(structure(38L, class = "modbox") + structure(-9L, class = "modbox"))))
# CHECK-NEXT: [1] 29
print(suppressWarnings(score(structure(39L, class = c("tier2", "tier1")), 1L)))
# CHECK-NEXT: [1] 149
print(suppressWarnings(score(structure(39L, class = "tier1"), 1L)))
# CHECK-NEXT: [1] 49
print(suppressWarnings(score(39L, 1L)))
# CHECK-NEXT: [1] 39
print(suppressWarnings(unclass(structure(39L, class = "modbox") + structure(9L, class = "modbox"))))
# CHECK-NEXT: [1] 48
print(suppressWarnings(score(structure(39L, class = c("tier2", "tier1")), 2L)))
# CHECK-NEXT: [1] 288
print(suppressWarnings(score(structure(39L, class = "tier1"), 2L)))
# CHECK-NEXT: [1] 88
print(suppressWarnings(score(39L, 2L)))
# CHECK-NEXT: [1] 78
print(suppressWarnings(unclass(structure(39L, class = "modbox") + structure(18L, class = "modbox"))))
# CHECK-NEXT: [1] 57
print(suppressWarnings(score(structure(39L, class = c("tier2", "tier1")), 3L)))
# CHECK-NEXT: [1] 427
print(suppressWarnings(score(structure(39L, class = "tier1"), 3L)))
# CHECK-NEXT: [1] 127
print(suppressWarnings(score(39L, 3L)))
# CHECK-NEXT: [1] 117
print(suppressWarnings(unclass(structure(39L, class = "modbox") + structure(27L, class = "modbox"))))
# CHECK-NEXT: [1] 66
print(suppressWarnings(score(structure(39L, class = c("tier2", "tier1")), -1L)))
# CHECK-NEXT: [1] -129
print(suppressWarnings(score(structure(39L, class = "tier1"), -1L)))
# CHECK-NEXT: [1] -29
print(suppressWarnings(score(39L, -1L)))
# CHECK-NEXT: [1] -39
print(suppressWarnings(unclass(structure(39L, class = "modbox") + structure(-9L, class = "modbox"))))
# CHECK-NEXT: [1] 30
print(suppressWarnings(score(structure(40L, class = c("tier2", "tier1")), 1L)))
# CHECK-NEXT: [1] 150
print(suppressWarnings(score(structure(40L, class = "tier1"), 1L)))
# CHECK-NEXT: [1] 50
print(suppressWarnings(score(40L, 1L)))
# CHECK-NEXT: [1] 40
print(suppressWarnings(unclass(structure(40L, class = "modbox") + structure(9L, class = "modbox"))))
# CHECK-NEXT: [1] 49
print(suppressWarnings(score(structure(40L, class = c("tier2", "tier1")), 2L)))
# CHECK-NEXT: [1] 290
print(suppressWarnings(score(structure(40L, class = "tier1"), 2L)))
# CHECK-NEXT: [1] 90
print(suppressWarnings(score(40L, 2L)))
# CHECK-NEXT: [1] 80
print(suppressWarnings(unclass(structure(40L, class = "modbox") + structure(18L, class = "modbox"))))
# CHECK-NEXT: [1] 58
print(suppressWarnings(score(structure(40L, class = c("tier2", "tier1")), 3L)))
# CHECK-NEXT: [1] 430
print(suppressWarnings(score(structure(40L, class = "tier1"), 3L)))
# CHECK-NEXT: [1] 130
print(suppressWarnings(score(40L, 3L)))
# CHECK-NEXT: [1] 120
print(suppressWarnings(unclass(structure(40L, class = "modbox") + structure(27L, class = "modbox"))))
# CHECK-NEXT: [1] 67
print(suppressWarnings(score(structure(40L, class = c("tier2", "tier1")), -1L)))
# CHECK-NEXT: [1] -130
print(suppressWarnings(score(structure(40L, class = "tier1"), -1L)))
# CHECK-NEXT: [1] -30
print(suppressWarnings(score(40L, -1L)))
# CHECK-NEXT: [1] -40
print(suppressWarnings(unclass(structure(40L, class = "modbox") + structure(-9L, class = "modbox"))))
# CHECK-NEXT: [1] 31
print(suppressWarnings(score(structure(41L, class = c("tier2", "tier1")), 1L)))
# CHECK-NEXT: [1] 151
print(suppressWarnings(score(structure(41L, class = "tier1"), 1L)))
# CHECK-NEXT: [1] 51
print(suppressWarnings(score(41L, 1L)))
# CHECK-NEXT: [1] 41
print(suppressWarnings(unclass(structure(41L, class = "modbox") + structure(9L, class = "modbox"))))
# CHECK-NEXT: [1] 50
print(suppressWarnings(score(structure(41L, class = c("tier2", "tier1")), 2L)))
# CHECK-NEXT: [1] 292
print(suppressWarnings(score(structure(41L, class = "tier1"), 2L)))
# CHECK-NEXT: [1] 92
print(suppressWarnings(score(41L, 2L)))
# CHECK-NEXT: [1] 82
print(suppressWarnings(unclass(structure(41L, class = "modbox") + structure(18L, class = "modbox"))))
# CHECK-NEXT: [1] 59
print(suppressWarnings(score(structure(41L, class = c("tier2", "tier1")), 3L)))
# CHECK-NEXT: [1] 433
print(suppressWarnings(score(structure(41L, class = "tier1"), 3L)))
# CHECK-NEXT: [1] 133
print(suppressWarnings(score(41L, 3L)))
# CHECK-NEXT: [1] 123
print(suppressWarnings(unclass(structure(41L, class = "modbox") + structure(27L, class = "modbox"))))
# CHECK-NEXT: [1] 68
print(suppressWarnings(score(structure(41L, class = c("tier2", "tier1")), -1L)))
# CHECK-NEXT: [1] -131
print(suppressWarnings(score(structure(41L, class = "tier1"), -1L)))
# CHECK-NEXT: [1] -31
print(suppressWarnings(score(41L, -1L)))
# CHECK-NEXT: [1] -41
print(suppressWarnings(unclass(structure(41L, class = "modbox") + structure(-9L, class = "modbox"))))
# CHECK-NEXT: [1] 32
print(suppressWarnings(score(structure(42L, class = c("tier2", "tier1")), 1L)))
# CHECK-NEXT: [1] 152
print(suppressWarnings(score(structure(42L, class = "tier1"), 1L)))
# CHECK-NEXT: [1] 52
print(suppressWarnings(score(42L, 1L)))
# CHECK-NEXT: [1] 42
print(suppressWarnings(unclass(structure(42L, class = "modbox") + structure(9L, class = "modbox"))))
# CHECK-NEXT: [1] 51
print(suppressWarnings(score(structure(42L, class = c("tier2", "tier1")), 2L)))
# CHECK-NEXT: [1] 294
print(suppressWarnings(score(structure(42L, class = "tier1"), 2L)))
# CHECK-NEXT: [1] 94
print(suppressWarnings(score(42L, 2L)))
# CHECK-NEXT: [1] 84
print(suppressWarnings(unclass(structure(42L, class = "modbox") + structure(18L, class = "modbox"))))
# CHECK-NEXT: [1] 60
print(suppressWarnings(score(structure(42L, class = c("tier2", "tier1")), 3L)))
# CHECK-NEXT: [1] 436
print(suppressWarnings(score(structure(42L, class = "tier1"), 3L)))
# CHECK-NEXT: [1] 136
print(suppressWarnings(score(42L, 3L)))
# CHECK-NEXT: [1] 126
print(suppressWarnings(unclass(structure(42L, class = "modbox") + structure(27L, class = "modbox"))))
# CHECK-NEXT: [1] 69
print(suppressWarnings(score(structure(42L, class = c("tier2", "tier1")), -1L)))
# CHECK-NEXT: [1] -132
print(suppressWarnings(score(structure(42L, class = "tier1"), -1L)))
# CHECK-NEXT: [1] -32
print(suppressWarnings(score(42L, -1L)))
# CHECK-NEXT: [1] -42
print(suppressWarnings(unclass(structure(42L, class = "modbox") + structure(-9L, class = "modbox"))))
# CHECK-NEXT: [1] 33
print(suppressWarnings(score(structure(43L, class = c("tier2", "tier1")), 1L)))
# CHECK-NEXT: [1] 153
print(suppressWarnings(score(structure(43L, class = "tier1"), 1L)))
# CHECK-NEXT: [1] 53
print(suppressWarnings(score(43L, 1L)))
# CHECK-NEXT: [1] 43
print(suppressWarnings(unclass(structure(43L, class = "modbox") + structure(9L, class = "modbox"))))
# CHECK-NEXT: [1] 52
print(suppressWarnings(score(structure(43L, class = c("tier2", "tier1")), 2L)))
# CHECK-NEXT: [1] 296
print(suppressWarnings(score(structure(43L, class = "tier1"), 2L)))
# CHECK-NEXT: [1] 96
print(suppressWarnings(score(43L, 2L)))
# CHECK-NEXT: [1] 86
print(suppressWarnings(unclass(structure(43L, class = "modbox") + structure(18L, class = "modbox"))))
# CHECK-NEXT: [1] 61
print(suppressWarnings(score(structure(43L, class = c("tier2", "tier1")), 3L)))
# CHECK-NEXT: [1] 439
print(suppressWarnings(score(structure(43L, class = "tier1"), 3L)))
# CHECK-NEXT: [1] 139
print(suppressWarnings(score(43L, 3L)))
# CHECK-NEXT: [1] 129
print(suppressWarnings(unclass(structure(43L, class = "modbox") + structure(27L, class = "modbox"))))
# CHECK-NEXT: [1] 70
print(suppressWarnings(score(structure(43L, class = c("tier2", "tier1")), -1L)))
# CHECK-NEXT: [1] -133
print(suppressWarnings(score(structure(43L, class = "tier1"), -1L)))
# CHECK-NEXT: [1] -33
print(suppressWarnings(score(43L, -1L)))
# CHECK-NEXT: [1] -43
print(suppressWarnings(unclass(structure(43L, class = "modbox") + structure(-9L, class = "modbox"))))
# CHECK-NEXT: [1] 34
print(suppressWarnings(score(structure(44L, class = c("tier2", "tier1")), 1L)))
# CHECK-NEXT: [1] 154
print(suppressWarnings(score(structure(44L, class = "tier1"), 1L)))
# CHECK-NEXT: [1] 54
print(suppressWarnings(score(44L, 1L)))
# CHECK-NEXT: [1] 44
print(suppressWarnings(unclass(structure(44L, class = "modbox") + structure(9L, class = "modbox"))))
# CHECK-NEXT: [1] 53
print(suppressWarnings(score(structure(44L, class = c("tier2", "tier1")), 2L)))
# CHECK-NEXT: [1] 298
print(suppressWarnings(score(structure(44L, class = "tier1"), 2L)))
# CHECK-NEXT: [1] 98
print(suppressWarnings(score(44L, 2L)))
# CHECK-NEXT: [1] 88
print(suppressWarnings(unclass(structure(44L, class = "modbox") + structure(18L, class = "modbox"))))
# CHECK-NEXT: [1] 62
print(suppressWarnings(score(structure(44L, class = c("tier2", "tier1")), 3L)))
# CHECK-NEXT: [1] 442
print(suppressWarnings(score(structure(44L, class = "tier1"), 3L)))
# CHECK-NEXT: [1] 142
print(suppressWarnings(score(44L, 3L)))
# CHECK-NEXT: [1] 132
print(suppressWarnings(unclass(structure(44L, class = "modbox") + structure(27L, class = "modbox"))))
# CHECK-NEXT: [1] 71
print(suppressWarnings(score(structure(44L, class = c("tier2", "tier1")), -1L)))
# CHECK-NEXT: [1] -134
print(suppressWarnings(score(structure(44L, class = "tier1"), -1L)))
# CHECK-NEXT: [1] -34
print(suppressWarnings(score(44L, -1L)))
# CHECK-NEXT: [1] -44
print(suppressWarnings(unclass(structure(44L, class = "modbox") + structure(-9L, class = "modbox"))))
# CHECK-NEXT: [1] 35
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -7.0, v = -4.0), 2.0)))
# CHECK-NEXT: [1] 22
print(suppressWarnings(c(length(structure(1L:2L, class = "modbox")), length(1L:2L))))
# CHECK-NEXT: [1] 777   2
print(suppressWarnings(inherits(structure(1L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -6.0, v = 1.0), 3.0)))
# CHECK-NEXT: [1] 21
print(suppressWarnings(c(length(structure(1L:3L, class = "modbox")), length(1L:3L))))
# CHECK-NEXT: [1] 777   3
print(suppressWarnings(inherits(structure(2L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -5.0, v = 6.0), 4.0)))
# CHECK-NEXT: [1] 44
print(suppressWarnings(c(length(structure(1L:4L, class = "modbox")), length(1L:4L))))
# CHECK-NEXT: [1] 777   4
print(suppressWarnings(inherits(structure(3L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -4.0, v = -8.0), 1.0)))
# CHECK-NEXT: [1] 12
print(suppressWarnings(c(length(structure(1L:5L, class = "modbox")), length(1L:5L))))
# CHECK-NEXT: [1] 777   5
print(suppressWarnings(inherits(structure(4L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -3.0, v = -3.0), 2.0)))
# CHECK-NEXT: [1] 12
print(suppressWarnings(c(length(structure(1L:1L, class = "modbox")), length(1L:1L))))
# CHECK-NEXT: [1] 777   1
print(suppressWarnings(inherits(structure(5L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -2.0, v = 2.0), 3.0)))
# CHECK-NEXT: [1] 12
print(suppressWarnings(c(length(structure(1L:2L, class = "modbox")), length(1L:2L))))
# CHECK-NEXT: [1] 777   2
print(suppressWarnings(inherits(structure(6L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -1.0, v = 7.0), 4.0)))
# CHECK-NEXT: [1] 32
print(suppressWarnings(c(length(structure(1L:3L, class = "modbox")), length(1L:3L))))
# CHECK-NEXT: [1] 777   3
print(suppressWarnings(inherits(structure(7L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 0.0, v = -7.0), 1.0)))
# CHECK-NEXT: [1] 7
print(suppressWarnings(c(length(structure(1L:4L, class = "modbox")), length(1L:4L))))
# CHECK-NEXT: [1] 777   4
print(suppressWarnings(inherits(structure(8L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 1.0, v = -2.0), 2.0)))
# CHECK-NEXT: [1] 6
print(suppressWarnings(c(length(structure(1L:5L, class = "modbox")), length(1L:5L))))
# CHECK-NEXT: [1] 777   5
print(suppressWarnings(inherits(structure(9L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 2.0, v = 3.0), 3.0)))
# CHECK-NEXT: [1] 15
print(suppressWarnings(c(length(structure(1L:1L, class = "modbox")), length(1L:1L))))
# CHECK-NEXT: [1] 777   1
print(suppressWarnings(inherits(structure(10L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 3.0, v = 8.0), 4.0)))
# CHECK-NEXT: [1] 44
print(suppressWarnings(c(length(structure(1L:2L, class = "modbox")), length(1L:2L))))
# CHECK-NEXT: [1] 777   2
print(suppressWarnings(inherits(structure(11L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 4.0, v = -6.0), 1.0)))
# CHECK-NEXT: [1] 10
print(suppressWarnings(c(length(structure(1L:3L, class = "modbox")), length(1L:3L))))
# CHECK-NEXT: [1] 777   3
print(suppressWarnings(inherits(structure(12L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 5.0, v = -1.0), 2.0)))
# CHECK-NEXT: [1] 12
print(suppressWarnings(c(length(structure(1L:4L, class = "modbox")), length(1L:4L))))
# CHECK-NEXT: [1] 777   4
print(suppressWarnings(inherits(structure(13L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 6.0, v = 4.0), 3.0)))
# CHECK-NEXT: [1] 30
print(suppressWarnings(c(length(structure(1L:5L, class = "modbox")), length(1L:5L))))
# CHECK-NEXT: [1] 777   5
print(suppressWarnings(inherits(structure(14L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 7.0, v = 9.0), 4.0)))
# CHECK-NEXT: [1] 64
print(suppressWarnings(c(length(structure(1L:1L, class = "modbox")), length(1L:1L))))
# CHECK-NEXT: [1] 777   1
print(suppressWarnings(inherits(structure(15L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 8.0, v = -5.0), 1.0)))
# CHECK-NEXT: [1] 13
print(suppressWarnings(c(length(structure(1L:2L, class = "modbox")), length(1L:2L))))
# CHECK-NEXT: [1] 777   2
print(suppressWarnings(inherits(structure(16L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -8.0, v = 0.0), 2.0)))
# CHECK-NEXT: [1] 16
print(suppressWarnings(c(length(structure(1L:3L, class = "modbox")), length(1L:3L))))
# CHECK-NEXT: [1] 777   3
print(suppressWarnings(inherits(structure(17L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -7.0, v = 5.0), 3.0)))
# CHECK-NEXT: [1] 36
print(suppressWarnings(c(length(structure(1L:4L, class = "modbox")), length(1L:4L))))
# CHECK-NEXT: [1] 777   4
print(suppressWarnings(inherits(structure(18L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -6.0, v = -9.0), 4.0)))
# CHECK-NEXT: [1] 60
print(suppressWarnings(c(length(structure(1L:5L, class = "modbox")), length(1L:5L))))
# CHECK-NEXT: [1] 777   5
print(suppressWarnings(inherits(structure(19L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -5.0, v = -4.0), 1.0)))
# CHECK-NEXT: [1] 9
print(suppressWarnings(c(length(structure(1L:1L, class = "modbox")), length(1L:1L))))
# CHECK-NEXT: [1] 777   1
print(suppressWarnings(inherits(structure(20L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -4.0, v = 1.0), 2.0)))
# CHECK-NEXT: [1] 10
print(suppressWarnings(c(length(structure(1L:2L, class = "modbox")), length(1L:2L))))
# CHECK-NEXT: [1] 777   2
print(suppressWarnings(inherits(structure(21L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -3.0, v = 6.0), 3.0)))
# CHECK-NEXT: [1] 27
print(suppressWarnings(c(length(structure(1L:3L, class = "modbox")), length(1L:3L))))
# CHECK-NEXT: [1] 777   3
print(suppressWarnings(inherits(structure(22L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -2.0, v = -8.0), 4.0)))
# CHECK-NEXT: [1] 40
print(suppressWarnings(c(length(structure(1L:4L, class = "modbox")), length(1L:4L))))
# CHECK-NEXT: [1] 777   4
print(suppressWarnings(inherits(structure(23L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -1.0, v = -3.0), 1.0)))
# CHECK-NEXT: [1] 4
print(suppressWarnings(c(length(structure(1L:5L, class = "modbox")), length(1L:5L))))
# CHECK-NEXT: [1] 777   5
print(suppressWarnings(inherits(structure(24L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 0.0, v = 2.0), 2.0)))
# CHECK-NEXT: [1] 4
print(suppressWarnings(c(length(structure(1L:1L, class = "modbox")), length(1L:1L))))
# CHECK-NEXT: [1] 777   1
print(suppressWarnings(inherits(structure(25L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 1.0, v = 7.0), 3.0)))
# CHECK-NEXT: [1] 24
print(suppressWarnings(c(length(structure(1L:2L, class = "modbox")), length(1L:2L))))
# CHECK-NEXT: [1] 777   2
print(suppressWarnings(inherits(structure(26L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 2.0, v = -7.0), 4.0)))
# CHECK-NEXT: [1] 36
print(suppressWarnings(c(length(structure(1L:3L, class = "modbox")), length(1L:3L))))
# CHECK-NEXT: [1] 777   3
print(suppressWarnings(inherits(structure(27L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 3.0, v = -2.0), 1.0)))
# CHECK-NEXT: [1] 5
print(suppressWarnings(c(length(structure(1L:4L, class = "modbox")), length(1L:4L))))
# CHECK-NEXT: [1] 777   4
print(suppressWarnings(inherits(structure(28L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 4.0, v = 3.0), 2.0)))
# CHECK-NEXT: [1] 14
print(suppressWarnings(c(length(structure(1L:5L, class = "modbox")), length(1L:5L))))
# CHECK-NEXT: [1] 777   5
print(suppressWarnings(inherits(structure(29L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 5.0, v = 8.0), 3.0)))
# CHECK-NEXT: [1] 39
print(suppressWarnings(c(length(structure(1L:1L, class = "modbox")), length(1L:1L))))
# CHECK-NEXT: [1] 777   1
print(suppressWarnings(inherits(structure(30L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 6.0, v = -6.0), 4.0)))
# CHECK-NEXT: [1] 48
print(suppressWarnings(c(length(structure(1L:2L, class = "modbox")), length(1L:2L))))
# CHECK-NEXT: [1] 777   2
print(suppressWarnings(inherits(structure(31L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 7.0, v = -1.0), 1.0)))
# CHECK-NEXT: [1] 8
print(suppressWarnings(c(length(structure(1L:3L, class = "modbox")), length(1L:3L))))
# CHECK-NEXT: [1] 777   3
print(suppressWarnings(inherits(structure(32L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 8.0, v = 4.0), 2.0)))
# CHECK-NEXT: [1] 24
print(suppressWarnings(c(length(structure(1L:4L, class = "modbox")), length(1L:4L))))
# CHECK-NEXT: [1] 777   4
print(suppressWarnings(inherits(structure(33L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -8.0, v = 9.0), 3.0)))
# CHECK-NEXT: [1] 51
print(suppressWarnings(c(length(structure(1L:5L, class = "modbox")), length(1L:5L))))
# CHECK-NEXT: [1] 777   5
print(suppressWarnings(inherits(structure(34L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -7.0, v = -5.0), 4.0)))
# CHECK-NEXT: [1] 48
print(suppressWarnings(c(length(structure(1L:1L, class = "modbox")), length(1L:1L))))
# CHECK-NEXT: [1] 777   1
print(suppressWarnings(inherits(structure(35L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -6.0, v = 0.0), 1.0)))
# CHECK-NEXT: [1] 6
print(suppressWarnings(c(length(structure(1L:2L, class = "modbox")), length(1L:2L))))
# CHECK-NEXT: [1] 777   2
print(suppressWarnings(inherits(structure(36L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -5.0, v = 5.0), 2.0)))
# CHECK-NEXT: [1] 20
print(suppressWarnings(c(length(structure(1L:3L, class = "modbox")), length(1L:3L))))
# CHECK-NEXT: [1] 777   3
print(suppressWarnings(inherits(structure(37L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -4.0, v = -9.0), 3.0)))
# CHECK-NEXT: [1] 39
print(suppressWarnings(c(length(structure(1L:4L, class = "modbox")), length(1L:4L))))
# CHECK-NEXT: [1] 777   4
print(suppressWarnings(inherits(structure(38L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -3.0, v = -4.0), 4.0)))
# CHECK-NEXT: [1] 28
print(suppressWarnings(c(length(structure(1L:5L, class = "modbox")), length(1L:5L))))
# CHECK-NEXT: [1] 777   5
print(suppressWarnings(inherits(structure(39L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -2.0, v = 1.0), 1.0)))
# CHECK-NEXT: [1] 3
print(suppressWarnings(c(length(structure(1L:1L, class = "modbox")), length(1L:1L))))
# CHECK-NEXT: [1] 777   1
print(suppressWarnings(inherits(structure(40L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -1.0, v = 6.0), 2.0)))
# CHECK-NEXT: [1] 14
print(suppressWarnings(c(length(structure(1L:2L, class = "modbox")), length(1L:2L))))
# CHECK-NEXT: [1] 777   2
print(suppressWarnings(inherits(structure(41L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 0.0, v = -8.0), 3.0)))
# CHECK-NEXT: [1] 24
print(suppressWarnings(c(length(structure(1L:3L, class = "modbox")), length(1L:3L))))
# CHECK-NEXT: [1] 777   3
print(suppressWarnings(inherits(structure(42L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 1.0, v = -3.0), 4.0)))
# CHECK-NEXT: [1] 16
print(suppressWarnings(c(length(structure(1L:4L, class = "modbox")), length(1L:4L))))
# CHECK-NEXT: [1] 777   4
print(suppressWarnings(inherits(structure(43L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 2.0, v = 2.0), 1.0)))
# CHECK-NEXT: [1] 4
print(suppressWarnings(c(length(structure(1L:5L, class = "modbox")), length(1L:5L))))
# CHECK-NEXT: [1] 777   5
print(suppressWarnings(inherits(structure(44L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 3.0, v = 7.0), 2.0)))
# CHECK-NEXT: [1] 20
print(suppressWarnings(c(length(structure(1L:1L, class = "modbox")), length(1L:1L))))
# CHECK-NEXT: [1] 777   1
print(suppressWarnings(inherits(structure(45L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 4.0, v = -7.0), 3.0)))
# CHECK-NEXT: [1] 33
print(suppressWarnings(c(length(structure(1L:2L, class = "modbox")), length(1L:2L))))
# CHECK-NEXT: [1] 777   2
print(suppressWarnings(inherits(structure(46L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 5.0, v = -2.0), 4.0)))
# CHECK-NEXT: [1] 28
print(suppressWarnings(c(length(structure(1L:3L, class = "modbox")), length(1L:3L))))
# CHECK-NEXT: [1] 777   3
print(suppressWarnings(inherits(structure(47L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 6.0, v = 3.0), 1.0)))
# CHECK-NEXT: [1] 9
print(suppressWarnings(c(length(structure(1L:4L, class = "modbox")), length(1L:4L))))
# CHECK-NEXT: [1] 777   4
print(suppressWarnings(inherits(structure(48L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 7.0, v = 8.0), 2.0)))
# CHECK-NEXT: [1] 30
print(suppressWarnings(c(length(structure(1L:5L, class = "modbox")), length(1L:5L))))
# CHECK-NEXT: [1] 777   5
print(suppressWarnings(inherits(structure(49L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 8.0, v = -6.0), 3.0)))
# CHECK-NEXT: [1] 42
print(suppressWarnings(c(length(structure(1L:1L, class = "modbox")), length(1L:1L))))
# CHECK-NEXT: [1] 777   1
print(suppressWarnings(inherits(structure(50L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -8.0, v = -1.0), 4.0)))
# CHECK-NEXT: [1] 36
print(suppressWarnings(c(length(structure(1L:2L, class = "modbox")), length(1L:2L))))
# CHECK-NEXT: [1] 777   2
print(suppressWarnings(inherits(structure(51L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -7.0, v = 4.0), 1.0)))
# CHECK-NEXT: [1] 11
print(suppressWarnings(c(length(structure(1L:3L, class = "modbox")), length(1L:3L))))
# CHECK-NEXT: [1] 777   3
print(suppressWarnings(inherits(structure(52L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -6.0, v = 9.0), 2.0)))
# CHECK-NEXT: [1] 30
print(suppressWarnings(c(length(structure(1L:4L, class = "modbox")), length(1L:4L))))
# CHECK-NEXT: [1] 777   4
print(suppressWarnings(inherits(structure(53L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -5.0, v = -5.0), 3.0)))
# CHECK-NEXT: [1] 30
print(suppressWarnings(c(length(structure(1L:5L, class = "modbox")), length(1L:5L))))
# CHECK-NEXT: [1] 777   5
print(suppressWarnings(inherits(structure(54L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -4.0, v = 0.0), 4.0)))
# CHECK-NEXT: [1] 16
print(suppressWarnings(c(length(structure(1L:1L, class = "modbox")), length(1L:1L))))
# CHECK-NEXT: [1] 777   1
print(suppressWarnings(inherits(structure(55L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -3.0, v = 5.0), 1.0)))
# CHECK-NEXT: [1] 8
print(suppressWarnings(c(length(structure(1L:2L, class = "modbox")), length(1L:2L))))
# CHECK-NEXT: [1] 777   2
print(suppressWarnings(inherits(structure(56L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -2.0, v = -9.0), 2.0)))
# CHECK-NEXT: [1] 22
print(suppressWarnings(c(length(structure(1L:3L, class = "modbox")), length(1L:3L))))
# CHECK-NEXT: [1] 777   3
print(suppressWarnings(inherits(structure(57L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -1.0, v = -4.0), 3.0)))
# CHECK-NEXT: [1] 15
print(suppressWarnings(c(length(structure(1L:4L, class = "modbox")), length(1L:4L))))
# CHECK-NEXT: [1] 777   4
print(suppressWarnings(inherits(structure(58L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 0.0, v = 1.0), 4.0)))
# CHECK-NEXT: [1] 4
print(suppressWarnings(c(length(structure(1L:5L, class = "modbox")), length(1L:5L))))
# CHECK-NEXT: [1] 777   5
print(suppressWarnings(inherits(structure(59L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 1.0, v = 6.0), 1.0)))
# CHECK-NEXT: [1] 7
print(suppressWarnings(c(length(structure(1L:1L, class = "modbox")), length(1L:1L))))
# CHECK-NEXT: [1] 777   1
print(suppressWarnings(inherits(structure(60L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 2.0, v = -8.0), 2.0)))
# CHECK-NEXT: [1] 20
print(suppressWarnings(c(length(structure(1L:2L, class = "modbox")), length(1L:2L))))
# CHECK-NEXT: [1] 777   2
print(suppressWarnings(inherits(structure(61L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 3.0, v = -3.0), 3.0)))
# CHECK-NEXT: [1] 18
print(suppressWarnings(c(length(structure(1L:3L, class = "modbox")), length(1L:3L))))
# CHECK-NEXT: [1] 777   3
print(suppressWarnings(inherits(structure(62L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 4.0, v = 2.0), 4.0)))
# CHECK-NEXT: [1] 24
print(suppressWarnings(c(length(structure(1L:4L, class = "modbox")), length(1L:4L))))
# CHECK-NEXT: [1] 777   4
print(suppressWarnings(inherits(structure(63L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 5.0, v = 7.0), 1.0)))
# CHECK-NEXT: [1] 12
print(suppressWarnings(c(length(structure(1L:5L, class = "modbox")), length(1L:5L))))
# CHECK-NEXT: [1] 777   5
print(suppressWarnings(inherits(structure(64L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 6.0, v = -7.0), 2.0)))
# CHECK-NEXT: [1] 26
print(suppressWarnings(c(length(structure(1L:1L, class = "modbox")), length(1L:1L))))
# CHECK-NEXT: [1] 777   1
print(suppressWarnings(inherits(structure(65L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 7.0, v = -2.0), 3.0)))
# CHECK-NEXT: [1] 27
print(suppressWarnings(c(length(structure(1L:2L, class = "modbox")), length(1L:2L))))
# CHECK-NEXT: [1] 777   2
print(suppressWarnings(inherits(structure(66L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 8.0, v = 3.0), 4.0)))
# CHECK-NEXT: [1] 44
print(suppressWarnings(c(length(structure(1L:3L, class = "modbox")), length(1L:3L))))
# CHECK-NEXT: [1] 777   3
print(suppressWarnings(inherits(structure(67L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -8.0, v = 8.0), 1.0)))
# CHECK-NEXT: [1] 16
print(suppressWarnings(c(length(structure(1L:4L, class = "modbox")), length(1L:4L))))
# CHECK-NEXT: [1] 777   4
print(suppressWarnings(inherits(structure(68L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -7.0, v = -6.0), 2.0)))
# CHECK-NEXT: [1] 26
print(suppressWarnings(c(length(structure(1L:5L, class = "modbox")), length(1L:5L))))
# CHECK-NEXT: [1] 777   5
print(suppressWarnings(inherits(structure(69L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -6.0, v = -1.0), 3.0)))
# CHECK-NEXT: [1] 21
print(suppressWarnings(c(length(structure(1L:1L, class = "modbox")), length(1L:1L))))
# CHECK-NEXT: [1] 777   1
print(suppressWarnings(inherits(structure(70L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -5.0, v = 4.0), 4.0)))
# CHECK-NEXT: [1] 36
print(suppressWarnings(c(length(structure(1L:2L, class = "modbox")), length(1L:2L))))
# CHECK-NEXT: [1] 777   2
print(suppressWarnings(inherits(structure(71L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -4.0, v = 9.0), 1.0)))
# CHECK-NEXT: [1] 13
print(suppressWarnings(c(length(structure(1L:3L, class = "modbox")), length(1L:3L))))
# CHECK-NEXT: [1] 777   3
print(suppressWarnings(inherits(structure(72L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -3.0, v = -5.0), 2.0)))
# CHECK-NEXT: [1] 16
print(suppressWarnings(c(length(structure(1L:4L, class = "modbox")), length(1L:4L))))
# CHECK-NEXT: [1] 777   4
print(suppressWarnings(inherits(structure(73L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -2.0, v = 0.0), 3.0)))
# CHECK-NEXT: [1] 6
print(suppressWarnings(c(length(structure(1L:5L, class = "modbox")), length(1L:5L))))
# CHECK-NEXT: [1] 777   5
print(suppressWarnings(inherits(structure(74L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -1.0, v = 5.0), 4.0)))
# CHECK-NEXT: [1] 24
print(suppressWarnings(c(length(structure(1L:1L, class = "modbox")), length(1L:1L))))
# CHECK-NEXT: [1] 777   1
print(suppressWarnings(inherits(structure(75L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 0.0, v = -9.0), 1.0)))
# CHECK-NEXT: [1] 9
print(suppressWarnings(c(length(structure(1L:2L, class = "modbox")), length(1L:2L))))
# CHECK-NEXT: [1] 777   2
print(suppressWarnings(inherits(structure(76L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 1.0, v = -4.0), 2.0)))
# CHECK-NEXT: [1] 10
print(suppressWarnings(c(length(structure(1L:3L, class = "modbox")), length(1L:3L))))
# CHECK-NEXT: [1] 777   3
print(suppressWarnings(inherits(structure(77L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 2.0, v = 1.0), 3.0)))
# CHECK-NEXT: [1] 9
print(suppressWarnings(c(length(structure(1L:4L, class = "modbox")), length(1L:4L))))
# CHECK-NEXT: [1] 777   4
print(suppressWarnings(inherits(structure(78L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 3.0, v = 6.0), 4.0)))
# CHECK-NEXT: [1] 36
print(suppressWarnings(c(length(structure(1L:5L, class = "modbox")), length(1L:5L))))
# CHECK-NEXT: [1] 777   5
print(suppressWarnings(inherits(structure(79L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 4.0, v = -8.0), 1.0)))
# CHECK-NEXT: [1] 12
print(suppressWarnings(c(length(structure(1L:1L, class = "modbox")), length(1L:1L))))
# CHECK-NEXT: [1] 777   1
print(suppressWarnings(inherits(structure(80L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 5.0, v = -3.0), 2.0)))
# CHECK-NEXT: [1] 16
print(suppressWarnings(c(length(structure(1L:2L, class = "modbox")), length(1L:2L))))
# CHECK-NEXT: [1] 777   2
print(suppressWarnings(inherits(structure(81L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 6.0, v = 2.0), 3.0)))
# CHECK-NEXT: [1] 24
print(suppressWarnings(c(length(structure(1L:3L, class = "modbox")), length(1L:3L))))
# CHECK-NEXT: [1] 777   3
print(suppressWarnings(inherits(structure(82L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 7.0, v = 7.0), 4.0)))
# CHECK-NEXT: [1] 56
print(suppressWarnings(c(length(structure(1L:4L, class = "modbox")), length(1L:4L))))
# CHECK-NEXT: [1] 777   4
print(suppressWarnings(inherits(structure(83L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 8.0, v = -7.0), 1.0)))
# CHECK-NEXT: [1] 15
print(suppressWarnings(c(length(structure(1L:5L, class = "modbox")), length(1L:5L))))
# CHECK-NEXT: [1] 777   5
print(suppressWarnings(inherits(structure(84L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -8.0, v = -2.0), 2.0)))
# CHECK-NEXT: [1] 20
print(suppressWarnings(c(length(structure(1L:1L, class = "modbox")), length(1L:1L))))
# CHECK-NEXT: [1] 777   1
print(suppressWarnings(inherits(structure(85L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -7.0, v = 3.0), 3.0)))
# CHECK-NEXT: [1] 30
print(suppressWarnings(c(length(structure(1L:2L, class = "modbox")), length(1L:2L))))
# CHECK-NEXT: [1] 777   2
print(suppressWarnings(inherits(structure(86L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -6.0, v = 8.0), 4.0)))
# CHECK-NEXT: [1] 56
print(suppressWarnings(c(length(structure(1L:3L, class = "modbox")), length(1L:3L))))
# CHECK-NEXT: [1] 777   3
print(suppressWarnings(inherits(structure(87L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -5.0, v = -6.0), 1.0)))
# CHECK-NEXT: [1] 11
print(suppressWarnings(c(length(structure(1L:4L, class = "modbox")), length(1L:4L))))
# CHECK-NEXT: [1] 777   4
print(suppressWarnings(inherits(structure(88L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -4.0, v = -1.0), 2.0)))
# CHECK-NEXT: [1] 10
print(suppressWarnings(c(length(structure(1L:5L, class = "modbox")), length(1L:5L))))
# CHECK-NEXT: [1] 777   5
print(suppressWarnings(inherits(structure(89L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -3.0, v = 4.0), 3.0)))
# CHECK-NEXT: [1] 21
print(suppressWarnings(c(length(structure(1L:1L, class = "modbox")), length(1L:1L))))
# CHECK-NEXT: [1] 777   1
print(suppressWarnings(inherits(structure(90L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -2.0, v = 9.0), 4.0)))
# CHECK-NEXT: [1] 44
print(suppressWarnings(c(length(structure(1L:2L, class = "modbox")), length(1L:2L))))
# CHECK-NEXT: [1] 777   2
print(suppressWarnings(inherits(structure(91L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -1.0, v = -5.0), 1.0)))
# CHECK-NEXT: [1] 6
print(suppressWarnings(c(length(structure(1L:3L, class = "modbox")), length(1L:3L))))
# CHECK-NEXT: [1] 777   3
print(suppressWarnings(inherits(structure(92L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 0.0, v = 0.0), 2.0)))
# CHECK-NEXT: [1] 0
print(suppressWarnings(c(length(structure(1L:4L, class = "modbox")), length(1L:4L))))
# CHECK-NEXT: [1] 777   4
print(suppressWarnings(inherits(structure(93L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 1.0, v = 5.0), 3.0)))
# CHECK-NEXT: [1] 18
print(suppressWarnings(c(length(structure(1L:5L, class = "modbox")), length(1L:5L))))
# CHECK-NEXT: [1] 777   5
print(suppressWarnings(inherits(structure(94L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 2.0, v = -9.0), 4.0)))
# CHECK-NEXT: [1] 44
print(suppressWarnings(c(length(structure(1L:1L, class = "modbox")), length(1L:1L))))
# CHECK-NEXT: [1] 777   1
print(suppressWarnings(inherits(structure(95L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 3.0, v = -4.0), 1.0)))
# CHECK-NEXT: [1] 7
print(suppressWarnings(c(length(structure(1L:2L, class = "modbox")), length(1L:2L))))
# CHECK-NEXT: [1] 777   2
print(suppressWarnings(inherits(structure(96L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 4.0, v = 1.0), 2.0)))
# CHECK-NEXT: [1] 10
print(suppressWarnings(c(length(structure(1L:3L, class = "modbox")), length(1L:3L))))
# CHECK-NEXT: [1] 777   3
print(suppressWarnings(inherits(structure(97L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 5.0, v = 6.0), 3.0)))
# CHECK-NEXT: [1] 33
print(suppressWarnings(c(length(structure(1L:4L, class = "modbox")), length(1L:4L))))
# CHECK-NEXT: [1] 777   4
print(suppressWarnings(inherits(structure(98L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 6.0, v = -8.0), 4.0)))
# CHECK-NEXT: [1] 56
print(suppressWarnings(c(length(structure(1L:5L, class = "modbox")), length(1L:5L))))
# CHECK-NEXT: [1] 777   5
print(suppressWarnings(inherits(structure(99L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 7.0, v = -3.0), 1.0)))
# CHECK-NEXT: [1] 10
print(suppressWarnings(c(length(structure(1L:1L, class = "modbox")), length(1L:1L))))
# CHECK-NEXT: [1] 777   1
print(suppressWarnings(inherits(structure(100L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 8.0, v = 2.0), 2.0)))
# CHECK-NEXT: [1] 20
print(suppressWarnings(c(length(structure(1L:2L, class = "modbox")), length(1L:2L))))
# CHECK-NEXT: [1] 777   2
print(suppressWarnings(inherits(structure(101L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -8.0, v = 7.0), 3.0)))
# CHECK-NEXT: [1] 45
print(suppressWarnings(c(length(structure(1L:3L, class = "modbox")), length(1L:3L))))
# CHECK-NEXT: [1] 777   3
print(suppressWarnings(inherits(structure(102L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -7.0, v = -7.0), 4.0)))
# CHECK-NEXT: [1] 56
print(suppressWarnings(c(length(structure(1L:4L, class = "modbox")), length(1L:4L))))
# CHECK-NEXT: [1] 777   4
print(suppressWarnings(inherits(structure(103L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -6.0, v = -2.0), 1.0)))
# CHECK-NEXT: [1] 8
print(suppressWarnings(c(length(structure(1L:5L, class = "modbox")), length(1L:5L))))
# CHECK-NEXT: [1] 777   5
print(suppressWarnings(inherits(structure(104L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -5.0, v = 3.0), 2.0)))
# CHECK-NEXT: [1] 16
print(suppressWarnings(c(length(structure(1L:1L, class = "modbox")), length(1L:1L))))
# CHECK-NEXT: [1] 777   1
print(suppressWarnings(inherits(structure(105L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -4.0, v = 8.0), 3.0)))
# CHECK-NEXT: [1] 36
print(suppressWarnings(c(length(structure(1L:2L, class = "modbox")), length(1L:2L))))
# CHECK-NEXT: [1] 777   2
print(suppressWarnings(inherits(structure(106L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -3.0, v = -6.0), 4.0)))
# CHECK-NEXT: [1] 36
print(suppressWarnings(c(length(structure(1L:3L, class = "modbox")), length(1L:3L))))
# CHECK-NEXT: [1] 777   3
print(suppressWarnings(inherits(structure(107L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -2.0, v = -1.0), 1.0)))
# CHECK-NEXT: [1] 3
print(suppressWarnings(c(length(structure(1L:4L, class = "modbox")), length(1L:4L))))
# CHECK-NEXT: [1] 777   4
print(suppressWarnings(inherits(structure(108L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -1.0, v = 4.0), 2.0)))
# CHECK-NEXT: [1] 10
print(suppressWarnings(c(length(structure(1L:5L, class = "modbox")), length(1L:5L))))
# CHECK-NEXT: [1] 777   5
print(suppressWarnings(inherits(structure(109L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 0.0, v = 9.0), 3.0)))
# CHECK-NEXT: [1] 27
print(suppressWarnings(c(length(structure(1L:1L, class = "modbox")), length(1L:1L))))
# CHECK-NEXT: [1] 777   1
print(suppressWarnings(inherits(structure(110L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 1.0, v = -5.0), 4.0)))
# CHECK-NEXT: [1] 24
print(suppressWarnings(c(length(structure(1L:2L, class = "modbox")), length(1L:2L))))
# CHECK-NEXT: [1] 777   2
print(suppressWarnings(inherits(structure(111L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 2.0, v = 0.0), 1.0)))
# CHECK-NEXT: [1] 2
print(suppressWarnings(c(length(structure(1L:3L, class = "modbox")), length(1L:3L))))
# CHECK-NEXT: [1] 777   3
print(suppressWarnings(inherits(structure(112L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 3.0, v = 5.0), 2.0)))
# CHECK-NEXT: [1] 16
print(suppressWarnings(c(length(structure(1L:4L, class = "modbox")), length(1L:4L))))
# CHECK-NEXT: [1] 777   4
print(suppressWarnings(inherits(structure(113L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 4.0, v = -9.0), 3.0)))
# CHECK-NEXT: [1] 39
print(suppressWarnings(c(length(structure(1L:5L, class = "modbox")), length(1L:5L))))
# CHECK-NEXT: [1] 777   5
print(suppressWarnings(inherits(structure(114L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 5.0, v = -4.0), 4.0)))
# CHECK-NEXT: [1] 36
print(suppressWarnings(c(length(structure(1L:1L, class = "modbox")), length(1L:1L))))
# CHECK-NEXT: [1] 777   1
print(suppressWarnings(inherits(structure(115L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 6.0, v = 1.0), 1.0)))
# CHECK-NEXT: [1] 7
print(suppressWarnings(c(length(structure(1L:2L, class = "modbox")), length(1L:2L))))
# CHECK-NEXT: [1] 777   2
print(suppressWarnings(inherits(structure(116L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 7.0, v = 6.0), 2.0)))
# CHECK-NEXT: [1] 26
print(suppressWarnings(c(length(structure(1L:3L, class = "modbox")), length(1L:3L))))
# CHECK-NEXT: [1] 777   3
print(suppressWarnings(inherits(structure(117L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 8.0, v = -8.0), 3.0)))
# CHECK-NEXT: [1] 48
print(suppressWarnings(c(length(structure(1L:4L, class = "modbox")), length(1L:4L))))
# CHECK-NEXT: [1] 777   4
print(suppressWarnings(inherits(structure(118L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -8.0, v = -3.0), 4.0)))
# CHECK-NEXT: [1] 44
print(suppressWarnings(c(length(structure(1L:5L, class = "modbox")), length(1L:5L))))
# CHECK-NEXT: [1] 777   5
print(suppressWarnings(inherits(structure(119L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -7.0, v = 2.0), 1.0)))
# CHECK-NEXT: [1] 9
print(suppressWarnings(c(length(structure(1L:1L, class = "modbox")), length(1L:1L))))
# CHECK-NEXT: [1] 777   1
print(suppressWarnings(inherits(structure(120L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -6.0, v = 7.0), 2.0)))
# CHECK-NEXT: [1] 26
print(suppressWarnings(c(length(structure(1L:2L, class = "modbox")), length(1L:2L))))
# CHECK-NEXT: [1] 777   2
print(suppressWarnings(inherits(structure(121L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -5.0, v = -7.0), 3.0)))
# CHECK-NEXT: [1] 36
print(suppressWarnings(c(length(structure(1L:3L, class = "modbox")), length(1L:3L))))
# CHECK-NEXT: [1] 777   3
print(suppressWarnings(inherits(structure(122L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -4.0, v = -2.0), 4.0)))
# CHECK-NEXT: [1] 24
print(suppressWarnings(c(length(structure(1L:4L, class = "modbox")), length(1L:4L))))
# CHECK-NEXT: [1] 777   4
print(suppressWarnings(inherits(structure(123L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -3.0, v = 3.0), 1.0)))
# CHECK-NEXT: [1] 6
print(suppressWarnings(c(length(structure(1L:5L, class = "modbox")), length(1L:5L))))
# CHECK-NEXT: [1] 777   5
print(suppressWarnings(inherits(structure(124L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -2.0, v = 8.0), 2.0)))
# CHECK-NEXT: [1] 20
print(suppressWarnings(c(length(structure(1L:1L, class = "modbox")), length(1L:1L))))
# CHECK-NEXT: [1] 777   1
print(suppressWarnings(inherits(structure(125L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -1.0, v = -6.0), 3.0)))
# CHECK-NEXT: [1] 21
print(suppressWarnings(c(length(structure(1L:2L, class = "modbox")), length(1L:2L))))
# CHECK-NEXT: [1] 777   2
print(suppressWarnings(inherits(structure(126L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 0.0, v = -1.0), 4.0)))
# CHECK-NEXT: [1] 4
print(suppressWarnings(c(length(structure(1L:3L, class = "modbox")), length(1L:3L))))
# CHECK-NEXT: [1] 777   3
print(suppressWarnings(inherits(structure(127L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 1.0, v = 4.0), 1.0)))
# CHECK-NEXT: [1] 5
print(suppressWarnings(c(length(structure(1L:4L, class = "modbox")), length(1L:4L))))
# CHECK-NEXT: [1] 777   4
print(suppressWarnings(inherits(structure(128L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 2.0, v = 9.0), 2.0)))
# CHECK-NEXT: [1] 22
print(suppressWarnings(c(length(structure(1L:5L, class = "modbox")), length(1L:5L))))
# CHECK-NEXT: [1] 777   5
print(suppressWarnings(inherits(structure(129L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 3.0, v = -5.0), 3.0)))
# CHECK-NEXT: [1] 24
print(suppressWarnings(c(length(structure(1L:1L, class = "modbox")), length(1L:1L))))
# CHECK-NEXT: [1] 777   1
print(suppressWarnings(inherits(structure(130L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 4.0, v = 0.0), 4.0)))
# CHECK-NEXT: [1] 16
print(suppressWarnings(c(length(structure(1L:2L, class = "modbox")), length(1L:2L))))
# CHECK-NEXT: [1] 777   2
print(suppressWarnings(inherits(structure(131L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 5.0, v = 5.0), 1.0)))
# CHECK-NEXT: [1] 10
print(suppressWarnings(c(length(structure(1L:3L, class = "modbox")), length(1L:3L))))
# CHECK-NEXT: [1] 777   3
print(suppressWarnings(inherits(structure(132L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 6.0, v = -9.0), 2.0)))
# CHECK-NEXT: [1] 30
print(suppressWarnings(c(length(structure(1L:4L, class = "modbox")), length(1L:4L))))
# CHECK-NEXT: [1] 777   4
print(suppressWarnings(inherits(structure(133L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 7.0, v = -4.0), 3.0)))
# CHECK-NEXT: [1] 33
print(suppressWarnings(c(length(structure(1L:5L, class = "modbox")), length(1L:5L))))
# CHECK-NEXT: [1] 777   5
print(suppressWarnings(inherits(structure(134L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 8.0, v = 1.0), 4.0)))
# CHECK-NEXT: [1] 36
print(suppressWarnings(c(length(structure(1L:1L, class = "modbox")), length(1L:1L))))
# CHECK-NEXT: [1] 777   1
print(suppressWarnings(inherits(structure(135L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -8.0, v = 6.0), 1.0)))
# CHECK-NEXT: [1] 14
print(suppressWarnings(c(length(structure(1L:2L, class = "modbox")), length(1L:2L))))
# CHECK-NEXT: [1] 777   2
print(suppressWarnings(inherits(structure(136L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -7.0, v = -8.0), 2.0)))
# CHECK-NEXT: [1] 30
print(suppressWarnings(c(length(structure(1L:3L, class = "modbox")), length(1L:3L))))
# CHECK-NEXT: [1] 777   3
print(suppressWarnings(inherits(structure(137L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -6.0, v = -3.0), 3.0)))
# CHECK-NEXT: [1] 27
print(suppressWarnings(c(length(structure(1L:4L, class = "modbox")), length(1L:4L))))
# CHECK-NEXT: [1] 777   4
print(suppressWarnings(inherits(structure(138L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -5.0, v = 2.0), 4.0)))
# CHECK-NEXT: [1] 28
print(suppressWarnings(c(length(structure(1L:5L, class = "modbox")), length(1L:5L))))
# CHECK-NEXT: [1] 777   5
print(suppressWarnings(inherits(structure(139L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -4.0, v = 7.0), 1.0)))
# CHECK-NEXT: [1] 11
print(suppressWarnings(c(length(structure(1L:1L, class = "modbox")), length(1L:1L))))
# CHECK-NEXT: [1] 777   1
print(suppressWarnings(inherits(structure(140L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -3.0, v = -7.0), 2.0)))
# CHECK-NEXT: [1] 20
print(suppressWarnings(c(length(structure(1L:2L, class = "modbox")), length(1L:2L))))
# CHECK-NEXT: [1] 777   2
print(suppressWarnings(inherits(structure(141L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -2.0, v = -2.0), 3.0)))
# CHECK-NEXT: [1] 12
print(suppressWarnings(c(length(structure(1L:3L, class = "modbox")), length(1L:3L))))
# CHECK-NEXT: [1] 777   3
print(suppressWarnings(inherits(structure(142L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -1.0, v = 3.0), 4.0)))
# CHECK-NEXT: [1] 16
print(suppressWarnings(c(length(structure(1L:4L, class = "modbox")), length(1L:4L))))
# CHECK-NEXT: [1] 777   4
print(suppressWarnings(inherits(structure(143L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 0.0, v = 8.0), 1.0)))
# CHECK-NEXT: [1] 8
print(suppressWarnings(c(length(structure(1L:5L, class = "modbox")), length(1L:5L))))
# CHECK-NEXT: [1] 777   5
print(suppressWarnings(inherits(structure(144L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 1.0, v = -6.0), 2.0)))
# CHECK-NEXT: [1] 14
print(suppressWarnings(c(length(structure(1L:1L, class = "modbox")), length(1L:1L))))
# CHECK-NEXT: [1] 777   1
print(suppressWarnings(inherits(structure(145L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 2.0, v = -1.0), 3.0)))
# CHECK-NEXT: [1] 9
print(suppressWarnings(c(length(structure(1L:2L, class = "modbox")), length(1L:2L))))
# CHECK-NEXT: [1] 777   2
print(suppressWarnings(inherits(structure(146L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 3.0, v = 4.0), 4.0)))
# CHECK-NEXT: [1] 28
print(suppressWarnings(c(length(structure(1L:3L, class = "modbox")), length(1L:3L))))
# CHECK-NEXT: [1] 777   3
print(suppressWarnings(inherits(structure(147L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 4.0, v = 9.0), 1.0)))
# CHECK-NEXT: [1] 13
print(suppressWarnings(c(length(structure(1L:4L, class = "modbox")), length(1L:4L))))
# CHECK-NEXT: [1] 777   4
print(suppressWarnings(inherits(structure(148L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 5.0, v = -5.0), 2.0)))
# CHECK-NEXT: [1] 20
print(suppressWarnings(c(length(structure(1L:5L, class = "modbox")), length(1L:5L))))
# CHECK-NEXT: [1] 777   5
print(suppressWarnings(inherits(structure(149L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 6.0, v = 0.0), 3.0)))
# CHECK-NEXT: [1] 18
print(suppressWarnings(c(length(structure(1L:1L, class = "modbox")), length(1L:1L))))
# CHECK-NEXT: [1] 777   1
print(suppressWarnings(inherits(structure(150L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 7.0, v = 5.0), 4.0)))
# CHECK-NEXT: [1] 48
print(suppressWarnings(c(length(structure(1L:2L, class = "modbox")), length(1L:2L))))
# CHECK-NEXT: [1] 777   2
print(suppressWarnings(inherits(structure(151L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 8.0, v = -9.0), 1.0)))
# CHECK-NEXT: [1] 17
print(suppressWarnings(c(length(structure(1L:3L, class = "modbox")), length(1L:3L))))
# CHECK-NEXT: [1] 777   3
print(suppressWarnings(inherits(structure(152L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -8.0, v = -4.0), 2.0)))
# CHECK-NEXT: [1] 24
print(suppressWarnings(c(length(structure(1L:4L, class = "modbox")), length(1L:4L))))
# CHECK-NEXT: [1] 777   4
print(suppressWarnings(inherits(structure(153L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -7.0, v = 1.0), 3.0)))
# CHECK-NEXT: [1] 24
print(suppressWarnings(c(length(structure(1L:5L, class = "modbox")), length(1L:5L))))
# CHECK-NEXT: [1] 777   5
print(suppressWarnings(inherits(structure(154L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -6.0, v = 6.0), 4.0)))
# CHECK-NEXT: [1] 48
print(suppressWarnings(c(length(structure(1L:1L, class = "modbox")), length(1L:1L))))
# CHECK-NEXT: [1] 777   1
print(suppressWarnings(inherits(structure(155L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -5.0, v = -8.0), 1.0)))
# CHECK-NEXT: [1] 13
print(suppressWarnings(c(length(structure(1L:2L, class = "modbox")), length(1L:2L))))
# CHECK-NEXT: [1] 777   2
print(suppressWarnings(inherits(structure(156L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -4.0, v = -3.0), 2.0)))
# CHECK-NEXT: [1] 14
print(suppressWarnings(c(length(structure(1L:3L, class = "modbox")), length(1L:3L))))
# CHECK-NEXT: [1] 777   3
print(suppressWarnings(inherits(structure(157L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -3.0, v = 2.0), 3.0)))
# CHECK-NEXT: [1] 15
print(suppressWarnings(c(length(structure(1L:4L, class = "modbox")), length(1L:4L))))
# CHECK-NEXT: [1] 777   4
print(suppressWarnings(inherits(structure(158L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -2.0, v = 7.0), 4.0)))
# CHECK-NEXT: [1] 36
print(suppressWarnings(c(length(structure(1L:5L, class = "modbox")), length(1L:5L))))
# CHECK-NEXT: [1] 777   5
print(suppressWarnings(inherits(structure(159L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -1.0, v = -7.0), 1.0)))
# CHECK-NEXT: [1] 8
print(suppressWarnings(c(length(structure(1L:1L, class = "modbox")), length(1L:1L))))
# CHECK-NEXT: [1] 777   1
print(suppressWarnings(inherits(structure(160L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 0.0, v = -2.0), 2.0)))
# CHECK-NEXT: [1] 4
print(suppressWarnings(c(length(structure(1L:2L, class = "modbox")), length(1L:2L))))
# CHECK-NEXT: [1] 777   2
print(suppressWarnings(inherits(structure(161L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 1.0, v = 3.0), 3.0)))
# CHECK-NEXT: [1] 12
print(suppressWarnings(c(length(structure(1L:3L, class = "modbox")), length(1L:3L))))
# CHECK-NEXT: [1] 777   3
print(suppressWarnings(inherits(structure(162L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 2.0, v = 8.0), 4.0)))
# CHECK-NEXT: [1] 40
print(suppressWarnings(c(length(structure(1L:4L, class = "modbox")), length(1L:4L))))
# CHECK-NEXT: [1] 777   4
print(suppressWarnings(inherits(structure(163L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 3.0, v = -6.0), 1.0)))
# CHECK-NEXT: [1] 9
print(suppressWarnings(c(length(structure(1L:5L, class = "modbox")), length(1L:5L))))
# CHECK-NEXT: [1] 777   5
print(suppressWarnings(inherits(structure(164L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 4.0, v = -1.0), 2.0)))
# CHECK-NEXT: [1] 10
print(suppressWarnings(c(length(structure(1L:1L, class = "modbox")), length(1L:1L))))
# CHECK-NEXT: [1] 777   1
print(suppressWarnings(inherits(structure(165L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 5.0, v = 4.0), 3.0)))
# CHECK-NEXT: [1] 27
print(suppressWarnings(c(length(structure(1L:2L, class = "modbox")), length(1L:2L))))
# CHECK-NEXT: [1] 777   2
print(suppressWarnings(inherits(structure(166L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 6.0, v = 9.0), 4.0)))
# CHECK-NEXT: [1] 60
print(suppressWarnings(c(length(structure(1L:3L, class = "modbox")), length(1L:3L))))
# CHECK-NEXT: [1] 777   3
print(suppressWarnings(inherits(structure(167L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 7.0, v = -5.0), 1.0)))
# CHECK-NEXT: [1] 12
print(suppressWarnings(c(length(structure(1L:4L, class = "modbox")), length(1L:4L))))
# CHECK-NEXT: [1] 777   4
print(suppressWarnings(inherits(structure(168L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 8.0, v = 0.0), 2.0)))
# CHECK-NEXT: [1] 16
print(suppressWarnings(c(length(structure(1L:5L, class = "modbox")), length(1L:5L))))
# CHECK-NEXT: [1] 777   5
print(suppressWarnings(inherits(structure(169L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -8.0, v = 5.0), 3.0)))
# CHECK-NEXT: [1] 39
print(suppressWarnings(c(length(structure(1L:1L, class = "modbox")), length(1L:1L))))
# CHECK-NEXT: [1] 777   1
print(suppressWarnings(inherits(structure(170L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -7.0, v = -9.0), 4.0)))
# CHECK-NEXT: [1] 64
print(suppressWarnings(c(length(structure(1L:2L, class = "modbox")), length(1L:2L))))
# CHECK-NEXT: [1] 777   2
print(suppressWarnings(inherits(structure(171L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -6.0, v = -4.0), 1.0)))
# CHECK-NEXT: [1] 10
print(suppressWarnings(c(length(structure(1L:3L, class = "modbox")), length(1L:3L))))
# CHECK-NEXT: [1] 777   3
print(suppressWarnings(inherits(structure(172L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -5.0, v = 1.0), 2.0)))
# CHECK-NEXT: [1] 12
print(suppressWarnings(c(length(structure(1L:4L, class = "modbox")), length(1L:4L))))
# CHECK-NEXT: [1] 777   4
print(suppressWarnings(inherits(structure(173L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -4.0, v = 6.0), 3.0)))
# CHECK-NEXT: [1] 30
print(suppressWarnings(c(length(structure(1L:5L, class = "modbox")), length(1L:5L))))
# CHECK-NEXT: [1] 777   5
print(suppressWarnings(inherits(structure(174L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -3.0, v = -8.0), 4.0)))
# CHECK-NEXT: [1] 44
print(suppressWarnings(c(length(structure(1L:1L, class = "modbox")), length(1L:1L))))
# CHECK-NEXT: [1] 777   1
print(suppressWarnings(inherits(structure(175L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -2.0, v = -3.0), 1.0)))
# CHECK-NEXT: [1] 5
print(suppressWarnings(c(length(structure(1L:2L, class = "modbox")), length(1L:2L))))
# CHECK-NEXT: [1] 777   2
print(suppressWarnings(inherits(structure(176L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -1.0, v = 2.0), 2.0)))
# CHECK-NEXT: [1] 6
print(suppressWarnings(c(length(structure(1L:3L, class = "modbox")), length(1L:3L))))
# CHECK-NEXT: [1] 777   3
print(suppressWarnings(inherits(structure(177L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 0.0, v = 7.0), 3.0)))
# CHECK-NEXT: [1] 21
print(suppressWarnings(c(length(structure(1L:4L, class = "modbox")), length(1L:4L))))
# CHECK-NEXT: [1] 777   4
print(suppressWarnings(inherits(structure(178L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 1.0, v = -7.0), 4.0)))
# CHECK-NEXT: [1] 32
print(suppressWarnings(c(length(structure(1L:5L, class = "modbox")), length(1L:5L))))
# CHECK-NEXT: [1] 777   5
print(suppressWarnings(inherits(structure(179L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 2.0, v = -2.0), 1.0)))
# CHECK-NEXT: [1] 4
print(suppressWarnings(c(length(structure(1L:1L, class = "modbox")), length(1L:1L))))
# CHECK-NEXT: [1] 777   1
print(suppressWarnings(inherits(structure(180L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 3.0, v = 3.0), 2.0)))
# CHECK-NEXT: [1] 12
print(suppressWarnings(c(length(structure(1L:2L, class = "modbox")), length(1L:2L))))
# CHECK-NEXT: [1] 777   2
print(suppressWarnings(inherits(structure(181L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 4.0, v = 8.0), 3.0)))
# CHECK-NEXT: [1] 36
print(suppressWarnings(c(length(structure(1L:3L, class = "modbox")), length(1L:3L))))
# CHECK-NEXT: [1] 777   3
print(suppressWarnings(inherits(structure(182L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 5.0, v = -6.0), 4.0)))
# CHECK-NEXT: [1] 44
print(suppressWarnings(c(length(structure(1L:4L, class = "modbox")), length(1L:4L))))
# CHECK-NEXT: [1] 777   4
print(suppressWarnings(inherits(structure(183L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 6.0, v = -1.0), 1.0)))
# CHECK-NEXT: [1] 7
print(suppressWarnings(c(length(structure(1L:5L, class = "modbox")), length(1L:5L))))
# CHECK-NEXT: [1] 777   5
print(suppressWarnings(inherits(structure(184L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 7.0, v = 4.0), 2.0)))
# CHECK-NEXT: [1] 22
print(suppressWarnings(c(length(structure(1L:1L, class = "modbox")), length(1L:1L))))
# CHECK-NEXT: [1] 777   1
print(suppressWarnings(inherits(structure(185L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 8.0, v = 9.0), 3.0)))
# CHECK-NEXT: [1] 51
print(suppressWarnings(c(length(structure(1L:2L, class = "modbox")), length(1L:2L))))
# CHECK-NEXT: [1] 777   2
print(suppressWarnings(inherits(structure(186L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -8.0, v = -5.0), 4.0)))
# CHECK-NEXT: [1] 52
print(suppressWarnings(c(length(structure(1L:3L, class = "modbox")), length(1L:3L))))
# CHECK-NEXT: [1] 777   3
print(suppressWarnings(inherits(structure(187L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -7.0, v = 0.0), 1.0)))
# CHECK-NEXT: [1] 7
print(suppressWarnings(c(length(structure(1L:4L, class = "modbox")), length(1L:4L))))
# CHECK-NEXT: [1] 777   4
print(suppressWarnings(inherits(structure(188L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -6.0, v = 5.0), 2.0)))
# CHECK-NEXT: [1] 22
print(suppressWarnings(c(length(structure(1L:5L, class = "modbox")), length(1L:5L))))
# CHECK-NEXT: [1] 777   5
print(suppressWarnings(inherits(structure(189L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -5.0, v = -9.0), 3.0)))
# CHECK-NEXT: [1] 42
print(suppressWarnings(c(length(structure(1L:1L, class = "modbox")), length(1L:1L))))
# CHECK-NEXT: [1] 777   1
print(suppressWarnings(inherits(structure(190L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -4.0, v = -4.0), 4.0)))
# CHECK-NEXT: [1] 32
print(suppressWarnings(c(length(structure(1L:2L, class = "modbox")), length(1L:2L))))
# CHECK-NEXT: [1] 777   2
print(suppressWarnings(inherits(structure(191L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -3.0, v = 1.0), 1.0)))
# CHECK-NEXT: [1] 4
print(suppressWarnings(c(length(structure(1L:3L, class = "modbox")), length(1L:3L))))
# CHECK-NEXT: [1] 777   3
print(suppressWarnings(inherits(structure(192L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -2.0, v = 6.0), 2.0)))
# CHECK-NEXT: [1] 16
print(suppressWarnings(c(length(structure(1L:4L, class = "modbox")), length(1L:4L))))
# CHECK-NEXT: [1] 777   4
print(suppressWarnings(inherits(structure(193L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = -1.0, v = -8.0), 3.0)))
# CHECK-NEXT: [1] 27
print(suppressWarnings(c(length(structure(1L:5L, class = "modbox")), length(1L:5L))))
# CHECK-NEXT: [1] 777   5
print(suppressWarnings(inherits(structure(194L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 0.0, v = -3.0), 4.0)))
# CHECK-NEXT: [1] 12
print(suppressWarnings(c(length(structure(1L:1L, class = "modbox")), length(1L:1L))))
# CHECK-NEXT: [1] 777   1
print(suppressWarnings(inherits(structure(195L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 1.0, v = 2.0), 1.0)))
# CHECK-NEXT: [1] 3
print(suppressWarnings(c(length(structure(1L:2L, class = "modbox")), length(1L:2L))))
# CHECK-NEXT: [1] 777   2
print(suppressWarnings(inherits(structure(196L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 2.0, v = 7.0), 2.0)))
# CHECK-NEXT: [1] 18
print(suppressWarnings(c(length(structure(1L:3L, class = "modbox")), length(1L:3L))))
# CHECK-NEXT: [1] 777   3
print(suppressWarnings(inherits(structure(197L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 3.0, v = -7.0), 3.0)))
# CHECK-NEXT: [1] 30
print(suppressWarnings(c(length(structure(1L:4L, class = "modbox")), length(1L:4L))))
# CHECK-NEXT: [1] 777   4
print(suppressWarnings(inherits(structure(198L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(norm1_s4(new("Vec2S4", u = 4.0, v = -2.0), 4.0)))
# CHECK-NEXT: [1] 24
print(suppressWarnings(c(length(structure(1L:5L, class = "modbox")), length(1L:5L))))
# CHECK-NEXT: [1] 777   5
print(suppressWarnings(inherits(structure(199L, class = c("tier2", "tier1")), "tier1")))
# CHECK-NEXT: [1] TRUE
