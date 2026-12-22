# Third-party material

Wizzy's own code is MIT OR Apache-2.0 ([LICENSE-MIT](LICENSE-MIT), [LICENSE-APACHE](LICENSE-APACHE),
[NOTICE](NOTICE)). This page lists what is not ours: material copied or derived in this repository, and
the Rust crates that ship in a release. Every release archive also carries `third-party-notices.txt`, the
generated inventory of those crates with their licence texts.

The x86-64 Linux toolchain archives also carry the pinned Rust distribution's linker,
LLVM library, and self-contained musl libraries and startup objects. Their Rust distribution
notices are in `lib/wizzy/COPYRIGHT.html` and `lib/wizzy/COPYRIGHT-library.html`.

## Programs you build

A program compiled with `wzi` is yours and takes no Wizzy licence, but its executable contains the runtime archive
(`wizbin`, `wizexec`, `wizir`) and the crates beneath it, all MIT or Apache-2.0. If you give that executable to
anyone, ship the MIT or Apache-2.0 text and the copyright lines of those crates with it; the
`third-party-notices.txt` of the release you built with has them, and carrying the whole file is always enough.

## The notices file

`cargo-about` 0.9.3 reads `Cargo.lock` for the crates behind `wzi` (which contains the closures of `wizrun`
and `wizbin`) on every release target, normal dependencies only, checks each licence against the `accepted`
list in [about.toml](about.toml) and fails on any other, and fills [about.hbs](about.hbs). The release
workflow runs it once, puts the file in every archive and verifies it there; nothing generated is committed.
To produce it on demand:

```sh
cargo install --locked --features cli cargo-about --version 0.9.3
cargo about generate --locked --fail --manifest-path crates/wzi/Cargo.toml -o third-party-notices.txt about.hbs
```

## Copied or derived in this repository

| What | Where | From | Licence |
| --- | --- | --- | --- |
| Expected values of 91 exercises | `evals/exercism/` | Exercism [problem-specifications](https://github.com/exercism/problem-specifications), commit `4812c213a2647e2034ad5ac78155ce9265cdd171` | MIT, Copyright (c) 2014, 2019, 2021 Exercism |
| Port of Json, with its input document | `benchmarks/are-we-fast-yet/` | [Are We Fast Yet](https://github.com/smarr/are-we-fast-yet), whose value classes come from EclipseSource | MIT, Copyright (c) 2015 Stefan Marr; (c) 2013, 2015 EclipseSource |
| Ports of Bounce, List, Permute, Queens, Sieve, Storage and Towers | `benchmarks/are-we-fast-yet/` | Are We Fast Yet, "based on the SOM class library" | MIT, "Copyright (c) 2001-2016 see AUTHORS.md file" (the suite holds no such file) |
| Port of CD | `benchmarks/are-we-fast-yet/` | Are We Fast Yet. The Java entry file is under MIT and its helper files carry no notice; the JavaScript version and the SOM one ported from it are under BSD | MIT, Copyright (c) 2001-2016 Stefan Marr; and BSD, Copyright (c) 2001-2010 Purdue University, (C) 2015 Apple Inc. |
| Port of Havlak | `benchmarks/are-we-fast-yet/soak/` | Are We Fast Yet. The Java entry file is under MIT; the algorithm's files are Google's, one of which (`UnionFindNode`) carries the notice only in the SOM version | Apache-2.0 ([LICENSE-APACHE](LICENSE-APACHE)), Copyright 2011 Google Inc.; and MIT, Copyright (c) 2001-2016 Stefan Marr |
| Ports of NBody and Mandelbrot | `benchmarks/are-we-fast-yet/` | The Computer Language Benchmarks Game, through the suite | Revised BSD, Copyright 2008-2012 Isaac Gouy; for Mandelbrot also Copyright (C) 2004-2013 Brent Fulgham |
| Reference outputs (`*.stdout`) | `benchmarks/benchmarks-game/` | The Computer Language Benchmarks Game | Revised BSD, Copyright (c) 2004-2008 Brent Fulgham, 2005-2025 Isaac Gouy |
| Display-width rules and table | `crates/wizc/src/standard/unicode.wzi` | [unicode-width](https://github.com/unicode-rs/unicode-width) 0.2.3, built on the Unicode Character Database | MIT OR Apache-2.0, Copyright (c) 2015 The Rust Project Developers; data under the Unicode License v3, Copyright (c) 1991-2026 Unicode, Inc. |
| SQLite 3.54.1 and zstd 1.5.7, vendored C for the native-binding tests | `crates/wizc/tests/fixtures/native/` | sqlite.org; facebook/zstd | public domain; BSD, see `zstd/LICENSE` and the NOTICE beside them |
| Instrument Sans (`instrument-sans.woff2`) | `site/public/brand/`, served by the site | [Instrument/instrument-sans](https://github.com/Instrument/instrument-sans) | SIL Open Font License 1.1, Copyright 2022 The Instrument Sans Project Authors |
| Newsreader (`newsreader-*.woff2`) | `site/public/brand/`, served by the site | [productiontype/Newsreader](https://github.com/productiontype/Newsreader) | SIL Open Font License 1.1, Copyright 2020 The Newsreader Project Authors |
| Client scripts and styles in the published pages | `site/`, built from `site/pnpm-lock.yaml` | `astro`, `@astrojs/starlight`, Expressive Code, Pagefind | MIT, Copyright (c) 2021 Fred K. Schott; (c) 2023 Astro contributors; (c) 2023 Tibor Schiemann; 2022 Pagefind |
| Svelte runtime in Pagefind's default UI | `_astro/ui-core.*.js` and `pagefind/pagefind-ui.js` in the site build | [Svelte 4.2.20](https://github.com/sveltejs/svelte/blob/svelte@4.2.20/LICENSE.md), pinned by [Pagefind 1.6.0](https://github.com/Pagefind/pagefind/blob/v1.6.0/pagefind_ui/default/package-lock.json) | MIT, Copyright (c) 2016-23 [Svelte contributors](https://github.com/sveltejs/svelte/graphs/contributors) |

`evals/leetcode/` holds problem titles and numbers only. The published site's `client-licenses.md`
lists the package modules Vite bundled into browser scripts. The site also publishes the
[Pagefind browser notices](site/public/pagefind-licenses.txt) for its prebuilt JavaScript, styles,
and WebAssembly, including Snowball and the Rust standard library. The editor extension in
`editors/vscode/` is not released.

## Licence texts

### MIT, for Exercism

```text
The MIT License (MIT)

Copyright (c) 2014, 2019, 2021 Exercism

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

### MIT, for Are We Fast Yet, unicode-width and the site packages

The same text, with the copyright lines of the table above in place of Exercism's.

### Revised BSD, for the Computer Language Benchmarks Game

```text
Copyright 2008-2012 Isaac Gouy (Are We Fast Yet ports)
Copyright (C) 2004-2013 Brent Fulgham (Are We Fast Yet port of Mandelbrot)
Copyright (c) 2004-2008 Brent Fulgham, 2005-2025 Isaac Gouy (reference outputs)
All rights reserved.

Redistribution and use in source and binary forms, with or without modification, are permitted provided that the following conditions are met:

   Redistributions of source code must retain the above copyright notice, this list of conditions and the following disclaimer.

   Redistributions in binary form must reproduce the above copyright notice, this list of conditions and the following disclaimer in the documentation and/or other materials provided with the distribution.

   Neither the name of "The Computer Language Benchmarks Game" nor the name of "The Computer Language Shootout Benchmarks" nor the name "bencher" nor the names of its contributors may be used to endorse or promote products derived from this software without specific prior written permission.

THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS" AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT OWNER OR CONTRIBUTORS BE LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.
```

### BSD, for the CD benchmark

```text
Copyright (c) 2001-2010, Purdue University. All rights reserved.
Copyright (C) 2015 Apple Inc. All rights reserved.

Redistribution and use in source and binary forms, with or without
modification, are permitted provided that the following conditions are met:
 * Redistributions of source code must retain the above copyright
   notice, this list of conditions and the following disclaimer.
 * Redistributions in binary form must reproduce the above copyright
   notice, this list of conditions and the following disclaimer in the
   documentation and/or other materials provided with the distribution.
 * Neither the name of the Purdue University nor the
   names of its contributors may be used to endorse or promote products
   derived from this software without specific prior written permission.

THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS" AND
ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE IMPLIED
WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE
DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER BE LIABLE FOR ANY
DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES
(INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES;
LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND
ON ANY THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT
(INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE OF THIS
SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.
```

### Unicode License v3, for the display-width data

```text
UNICODE LICENSE V3

COPYRIGHT AND PERMISSION NOTICE

Copyright © 1991-2026 Unicode, Inc.

NOTICE TO USER: Carefully read the following legal agreement. BY
DOWNLOADING, INSTALLING, COPYING OR OTHERWISE USING DATA FILES, AND/OR
SOFTWARE, YOU UNEQUIVOCALLY ACCEPT, AND AGREE TO BE BOUND BY, ALL OF THE
TERMS AND CONDITIONS OF THIS AGREEMENT. IF YOU DO NOT AGREE, DO NOT
DOWNLOAD, INSTALL, COPY, DISTRIBUTE OR USE THE DATA FILES OR SOFTWARE.

Permission is hereby granted, free of charge, to any person obtaining a
copy of data files and any associated documentation (the "Data Files") or
software and any associated documentation (the "Software") to deal in the
Data Files or Software without restriction, including without limitation
the rights to use, copy, modify, merge, publish, distribute, and/or sell
copies of the Data Files or Software, and to permit persons to whom the
Data Files or Software are furnished to do so, provided that either (a)
this copyright and permission notice appear with all copies of the Data
Files or Software, or (b) this copyright and permission notice appear in
associated Documentation.

THE DATA FILES AND SOFTWARE ARE PROVIDED "AS IS", WITHOUT WARRANTY OF ANY
KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF
MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT OF
THIRD PARTY RIGHTS.

IN NO EVENT SHALL THE COPYRIGHT HOLDER OR HOLDERS INCLUDED IN THIS NOTICE
BE LIABLE FOR ANY CLAIM, OR ANY SPECIAL INDIRECT OR CONSEQUENTIAL DAMAGES,
OR ANY DAMAGES WHATSOEVER RESULTING FROM LOSS OF USE, DATA OR PROFITS,
WHETHER IN AN ACTION OF CONTRACT, NEGLIGENCE OR OTHER TORTIOUS ACTION,
ARISING OUT OF OR IN CONNECTION WITH THE USE OR PERFORMANCE OF THE DATA
FILES OR SOFTWARE.

Except as contained in this notice, the name of a copyright holder shall
not be used in advertising or otherwise to promote the sale, use or other
dealings in these Data Files or Software without prior written
authorization of the copyright holder.
```

### SIL Open Font License 1.1, for the fonts

```text
Copyright 2022 The Instrument Sans Project Authors (https://github.com/Instrument/instrument-sans)
Copyright 2020 The Newsreader Project Authors (http://github.com/productiontype/Newsreader)

This Font Software is licensed under the SIL Open Font License, Version 1.1.
This license is copied below, and is also available with a FAQ at:
https://scripts.sil.org/OFL


-----------------------------------------------------------
SIL OPEN FONT LICENSE Version 1.1 - 26 February 2007
-----------------------------------------------------------

PREAMBLE
The goals of the Open Font License (OFL) are to stimulate worldwide
development of collaborative font projects, to support the font creation
efforts of academic and linguistic communities, and to provide a free and
open framework in which fonts may be shared and improved in partnership
with others.

The OFL allows the licensed fonts to be used, studied, modified and
redistributed freely as long as they are not sold by themselves. The
fonts, including any derivative works, can be bundled, embedded, 
redistributed and/or sold with any software provided that any reserved
names are not used by derivative works. The fonts and derivatives,
however, cannot be released under any other type of license. The
requirement for fonts to remain under this license does not apply
to any document created using the fonts or their derivatives.

DEFINITIONS
"Font Software" refers to the set of files released by the Copyright
Holder(s) under this license and clearly marked as such. This may
include source files, build scripts and documentation.

"Reserved Font Name" refers to any names specified as such after the
copyright statement(s).

"Original Version" refers to the collection of Font Software components as
distributed by the Copyright Holder(s).

"Modified Version" refers to any derivative made by adding to, deleting,
or substituting -- in part or in whole -- any of the components of the
Original Version, by changing formats or by porting the Font Software to a
new environment.

"Author" refers to any designer, engineer, programmer, technical
writer or other person who contributed to the Font Software.

PERMISSION & CONDITIONS
Permission is hereby granted, free of charge, to any person obtaining
a copy of the Font Software, to use, study, copy, merge, embed, modify,
redistribute, and sell modified and unmodified copies of the Font
Software, subject to the following conditions:

1) Neither the Font Software nor any of its individual components,
in Original or Modified Versions, may be sold by itself.

2) Original or Modified Versions of the Font Software may be bundled,
redistributed and/or sold with any software, provided that each copy
contains the above copyright notice and this license. These can be
included either as stand-alone text files, human-readable headers or
in the appropriate machine-readable metadata fields within text or
binary files as long as those fields can be easily viewed by the user.

3) No Modified Version of the Font Software may use the Reserved Font
Name(s) unless explicit written permission is granted by the corresponding
Copyright Holder. This restriction only applies to the primary font name as
presented to the users.

4) The name(s) of the Copyright Holder(s) or the Author(s) of the Font
Software shall not be used to promote, endorse or advertise any
Modified Version, except to acknowledge the contribution(s) of the
Copyright Holder(s) and the Author(s) or with their explicit written
permission.

5) The Font Software, modified or unmodified, in part or in whole,
must be distributed entirely under this license, and must not be
distributed under any other license. The requirement for fonts to
remain under this license does not apply to any document created
using the Font Software.

TERMINATION
This license becomes null and void if any of the above conditions are
not met.

DISCLAIMER
THE FONT SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND,
EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO ANY WARRANTIES OF
MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT
OF COPYRIGHT, PATENT, TRADEMARK, OR OTHER RIGHT. IN NO EVENT SHALL THE
COPYRIGHT HOLDER BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY,
INCLUDING ANY GENERAL, SPECIAL, INDIRECT, INCIDENTAL, OR CONSEQUENTIAL
DAMAGES, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING
FROM, OUT OF THE USE OR INABILITY TO USE THE FONT SOFTWARE OR FROM
OTHER DEALINGS IN THE FONT SOFTWARE.
```
