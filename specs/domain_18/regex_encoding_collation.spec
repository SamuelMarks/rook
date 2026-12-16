# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Clean-room Room-1 Behavioral Specification Card for Multi-Engine Regex, EncodingTag, iconv, and Collation.

id = DOM18-REGEX-001
domain = 18
title = Fixed, POSIX-ERE, and PCRE perl=TRUE regex with backreferences, lookaround, regmatches, EncodingTag, and iconv
contract = Multi-engine regex supports fixed byte/UTF-8 scan, POSIX ERE, and perl=TRUE lookahead/lookbehind and capture backreferences; regmatches extracts and replaces matched spans; and EncodingTag tracks UTF-8, Latin-1, Bytes, and Native tags across iconv.

case = perl_lookahead_backref | gsub("([a-z]+)-(?=\\1)\\1", "<\\1>", "ab-ab cd-ef", perl = TRUE) => [1] "<ab> cd-ef"
case = regmatches_extract | regmatches("id=42", regexpr("[0-9]+", "id=42")) => [1] "42"
case = encoding_utf8_roundtrip | Encoding(enc2utf8("caf\u00e9")) => [1] "UTF-8"
