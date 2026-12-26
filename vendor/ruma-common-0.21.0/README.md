# ruma-common 0.21.0 (vendored for Koushi)

- Origin: crates.io `ruma-common` 0.21.0, `.crate` archive sha256
  `74abf470717970204715ca459e6262bfa2914661742a1b76666d393c302a67b7`
- Diff applied: the `Ruleset::get_match` part of ruma/ruma#2702 (`src/push.rs`),
  without its change of a public signature.
- `LICENSE` is copied from the ruma repository; the archive does not contain it.
- remove when a release with both changes exists

The upstream README follows.

---

# ruma-common

[![crates.io page](https://img.shields.io/crates/v/ruma-common.svg)](https://crates.io/crates/ruma-common)
[![docs.rs page](https://docs.rs/ruma-common/badge.svg)](https://docs.rs/ruma-common/)
![license: MIT](https://img.shields.io/crates/l/ruma-common.svg)

Common types for other Ruma crates.

The feature-gated modules are defined as follow:

## `api` module

Behind the `api` feature, core types used to define the requests and responses for each endpoint in
the various [Matrix](https://matrix.org/) API specifications. These types can be shared by client
and server code for all Matrix APIs.
