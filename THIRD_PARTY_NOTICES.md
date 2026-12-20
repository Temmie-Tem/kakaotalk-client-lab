# Third-party notices

## mooo (MIT)

The `loco` crate's frame, producer, BSON, SecureV3, and booking code is a Rust
port of code from `internal/protocol/loco`, `internal/protocol/booking`, and
`secure.go` in [mooo](https://github.com/frrad/mooo) at commit [`cffe9655b0abe364c78fab74fff68a7d1a963292`](https://github.com/frrad/mooo/tree/cffe9655b0abe364c78fab74fff68a7d1a963292).
The file `loco/src/loco_v3_public_key.der` contains the public key published
in mooo.

```text
MIT License

Copyright (c) 2026 Frederick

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

## kakaobridge (AGPL-3.0)

The comparison uses [kakaobridge](https://github.com/libhwang50/kakaobridge) at commit [`b499c3ab7cc0db0aadd01c1aad0eeb6988035bf7`](https://github.com/libhwang50/kakaobridge/tree/b499c3ab7cc0db0aadd01c1aad0eeb6988035bf7).

This repository includes no kakaobridge code. We wrote the comparison test
in `proof/kakaobridge_test.go`. When run against a separately obtained checkout,
the test imports the kakaobridge package. The local `sources/` directory is
excluded from this repository. Running the test combines it with AGPL-3.0
code. We do not distribute the resulting test binary here.

## Rust dependencies

Vendored Rust crates are excluded from this repository. Each crate is
licensed under the terms listed by that crate. `loco/Cargo.lock` pins the
dependency versions.

## Test vectors

The author produced the test vectors in `loco/vectors/` by observing the
official client with the author's own accounts. The author replaced
identifiers, tokens, keys, and nicknames with placeholders of the same
length as the original values.
