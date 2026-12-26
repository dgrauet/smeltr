# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.35.0](https://github.com/dgrauet/smeltr/compare/v0.34.0...v0.35.0) (2026-12-25)


### ⚠ BREAKING CHANGES

* **python:** the Python sidecar no longer installs on Python 3.10. v0.34.0 is the last release that supports it.

### Build System

* **python:** require python 3.11 ([#347](https://github.com/dgrauet/smeltr/issues/347)) ([3889e04](https://github.com/dgrauet/smeltr/commit/3889e046aea0f92a31d1aefed83adfd26aff2ec7))

## [0.34.0](https://github.com/dgrauet/smeltr/compare/v0.33.0...v0.34.0) (2026-12-23)


### Features

* report weights that never reach the layers that run, name GPU errors correctly ([#343](https://github.com/dgrauet/smeltr/issues/343)) ([71c1f33](https://github.com/dgrauet/smeltr/commit/71c1f33d1c3d8df1d30f205c9b7c75fa834aba44))

## [0.33.0](https://github.com/dgrauet/smeltr/compare/v0.32.0...v0.33.0) (2026-12-16)


### Features

* **tui:** disk and CPU in the flow view, now the default screen ([#335](https://github.com/dgrauet/smeltr/issues/335)) ([8741597](https://github.com/dgrauet/smeltr/commit/87415973e7fa199fc53beffd374d22aa70f6b05a))
* **tui:** interaction and movement in the flow view ([#337](https://github.com/dgrauet/smeltr/issues/337)) ([bceacd6](https://github.com/dgrauet/smeltr/commit/bceacd6c053d5d914b0cb73ccd401480b19427d6))

## [0.32.0](https://github.com/dgrauet/smeltr/compare/v0.31.2...v0.32.0) (2026-12-14)


### Features

* **tui:** add the flow view (memory map, GPU occupancy, scopes) ([#332](https://github.com/dgrauet/smeltr/issues/332)) ([c26c38d](https://github.com/dgrauet/smeltr/commit/c26c38d82c12cd483369af38c12d6e9f4fd1b5c5))

## [0.31.2](https://github.com/dgrauet/smeltr/compare/v0.31.1...v0.31.2) (2026-12-11)


### Bug Fixes

* **cli:** locate smeltrd in tests without assuming the target layout ([#328](https://github.com/dgrauet/smeltr/issues/328)) ([9258af8](https://github.com/dgrauet/smeltr/commit/9258af833702ade23b13329439fb426f48059876))

## [0.31.1](https://github.com/dgrauet/smeltr/compare/v0.31.0...v0.31.1) (2026-11-09)


### Build System

* **deps:** upgrade rmcp from 1.7 to 3.9 ([#325](https://github.com/dgrauet/smeltr/issues/325)) ([f4d170c](https://github.com/dgrauet/smeltr/commit/f4d170cae85ca12f2704eaf4bdf3e8311b8157e4)), closes [#324](https://github.com/dgrauet/smeltr/issues/324)

## [0.31.0](https://github.com/dgrauet/smeltr/compare/v0.30.1...v0.31.0) (2026-11-01)


### Features

* **ops:** report per-kernel GPU time split by dispatch count, add record --exact-ops ([#316](https://github.com/dgrauet/smeltr/issues/316)) ([e1138e7](https://github.com/dgrauet/smeltr/commit/e1138e7774cef51315b6a3d6d2651181d75ac90f)), closes [#314](https://github.com/dgrauet/smeltr/issues/314)


### Bug Fixes

* **metal-hook:** pool stage sample slots so sampling survives MLX warm-up ([#318](https://github.com/dgrauet/smeltr/issues/318)) ([6132da5](https://github.com/dgrauet/smeltr/commit/6132da5ff418ec768e44b8482c42b8c3e16ab754))

## [0.30.1](https://github.com/dgrauet/smeltr/compare/v0.30.0...v0.30.1) (2026-10-29)


### Bug Fixes

* **breakdown:** break ties so tied rows keep a stable order ([#311](https://github.com/dgrauet/smeltr/issues/311)) ([6387805](https://github.com/dgrauet/smeltr/commit/6387805040849d5495c20da7a82e276ca30523eb)), closes [#310](https://github.com/dgrauet/smeltr/issues/310)

## [0.30.0](https://github.com/dgrauet/smeltr/compare/v0.29.0...v0.30.0) (2026-10-28)


### Features

* **model-loads:** report tensors loaded from a weights file but never read ([#309](https://github.com/dgrauet/smeltr/issues/309)) ([e56b3b3](https://github.com/dgrauet/smeltr/commit/e56b3b311086a6cbaa192d78459c8b2b2db9ddfc)), closes [#308](https://github.com/dgrauet/smeltr/issues/308)


### Bug Fixes

* **deps:** bump tokio, zstd and chacha20 for new RustSec advisories ([#306](https://github.com/dgrauet/smeltr/issues/306)) ([52a1249](https://github.com/dgrauet/smeltr/commit/52a1249b08c4abe015d554be875e0f1a03be0106))

## [0.29.0](https://github.com/dgrauet/smeltr/compare/v0.28.16...v0.29.0) (2026-10-22)


### Features

* **memory:** per-scope GROWTH and notes when the tables cannot attribute memory ([#303](https://github.com/dgrauet/smeltr/issues/303)) ([2d2ab87](https://github.com/dgrauet/smeltr/commit/2d2ab87a6acbd7b785756f098e01475c5f3444c6)), closes [#300](https://github.com/dgrauet/smeltr/issues/300) [#301](https://github.com/dgrauet/smeltr/issues/301)


### Bug Fixes

* hook alloc-failure log once per process; footprint rows named after the post-exec image ([#302](https://github.com/dgrauet/smeltr/issues/302)) ([711e830](https://github.com/dgrauet/smeltr/commit/711e830fe95647ae7ea4b8180a048caf653475c5))

## [0.28.16](https://github.com/dgrauet/smeltr/compare/v0.28.15...v0.28.16) (2026-10-21)


### Bug Fixes

* **deps:** bump async-trait to 0.1.92 for clippy double_must_use ([#294](https://github.com/dgrauet/smeltr/issues/294)) ([cc01fda](https://github.com/dgrauet/smeltr/commit/cc01fdac212c2db50338509e2ad3506d1acc67ec))

## [0.28.15](https://github.com/dgrauet/smeltr/compare/v0.28.14...v0.28.15) (2026-09-27)


### Bug Fixes

* **cli:** guard smeltr export against the sessions store and silent overwrites ([#290](https://github.com/dgrauet/smeltr/issues/290)) ([aa29782](https://github.com/dgrauet/smeltr/commit/aa29782ce73fd282860136d1f8f2efefca0b10f4)), closes [#287](https://github.com/dgrauet/smeltr/issues/287)

## [0.28.14](https://github.com/dgrauet/smeltr/compare/v0.28.13...v0.28.14) (2026-09-27)


### Bug Fixes

* **core:** keep sessions readable across ENOSPC and crashes, report damaged data ([#284](https://github.com/dgrauet/smeltr/issues/284)) ([41b788c](https://github.com/dgrauet/smeltr/commit/41b788cb225477db60fc718d63d1d6ba34c34539))
* correct the analysis surfaces: export, breakdown, crash causes, caches ([#285](https://github.com/dgrauet/smeltr/issues/285)) ([5bb7bd5](https://github.com/dgrauet/smeltr/commit/5bb7bd5ee6257e9c581c66a806a0962eca606440)), closes [#270](https://github.com/dgrauet/smeltr/issues/270)
* identify ops by kernel symbol, name them by the whole PSO address, keep symbols under capture ([#281](https://github.com/dgrauet/smeltr/issues/281)) ([68ef86b](https://github.com/dgrauet/smeltr/commit/68ef86b36061ce3b0a338dcb2bbcb66266838708)), closes [#265](https://github.com/dgrauet/smeltr/issues/265)
* **mcp:** bound every tool result, stream and cache session reads, guard export_session ([#286](https://github.com/dgrauet/smeltr/issues/286)) ([1cd0431](https://github.com/dgrauet/smeltr/commit/1cd04312977e05de1b0e41846e787ca1a6bf8648))
* never let a failed log write kill the daemon ([#282](https://github.com/dgrauet/smeltr/issues/282)) ([025f806](https://github.com/dgrauet/smeltr/commit/025f80696f874a228d113badbdb023e8c21ac555))
* **record:** restore the record lifecycle fixes that [#281](https://github.com/dgrauet/smeltr/issues/281) reverted ([#288](https://github.com/dgrauet/smeltr/issues/288)) ([dc19540](https://github.com/dgrauet/smeltr/commit/dc195402f551cfb0f7ed5a1b2a54b75d3aface49)), closes [#269](https://github.com/dgrauet/smeltr/issues/269)

## [0.28.13](https://github.com/dgrauet/smeltr/compare/v0.28.12...v0.28.13) (2026-09-27)


### Bug Fixes

* **core:** keep sessions readable across ENOSPC and crashes, report damaged data ([#284](https://github.com/dgrauet/smeltr/issues/284)) ([41b788c](https://github.com/dgrauet/smeltr/commit/41b788cb225477db60fc718d63d1d6ba34c34539))
* correct the analysis surfaces: export, breakdown, crash causes, caches ([#285](https://github.com/dgrauet/smeltr/issues/285)) ([5bb7bd5](https://github.com/dgrauet/smeltr/commit/5bb7bd5ee6257e9c581c66a806a0962eca606440)), closes [#270](https://github.com/dgrauet/smeltr/issues/270)
* **daemon:** keep serving through accept errors, guard the socket, bound frames and post-mortems ([#276](https://github.com/dgrauet/smeltr/issues/276)) ([d51871a](https://github.com/dgrauet/smeltr/commit/d51871a51251c73e7807a95762700ba7807fe3f2)), closes [#267](https://github.com/dgrauet/smeltr/issues/267)
* **hook:** count wrapped command buffers once and share one commit tracker ([#275](https://github.com/dgrauet/smeltr/issues/275)) ([3e41afc](https://github.com/dgrauet/smeltr/commit/3e41afc8e57c847c631aabce4c7ba9f1eeca9b18))
* identify ops by kernel symbol, name them by the whole PSO address, keep symbols under capture ([#281](https://github.com/dgrauet/smeltr/issues/281)) ([68ef86b](https://github.com/dgrauet/smeltr/commit/68ef86b36061ce3b0a338dcb2bbcb66266838708)), closes [#265](https://github.com/dgrauet/smeltr/issues/265)
* **mcp:** bound every tool result, stream and cache session reads, guard export_session ([#286](https://github.com/dgrauet/smeltr/issues/286)) ([1cd0431](https://github.com/dgrauet/smeltr/commit/1cd04312977e05de1b0e41846e787ca1a6bf8648))
* never let a failed log write kill the daemon ([#282](https://github.com/dgrauet/smeltr/issues/282)) ([025f806](https://github.com/dgrauet/smeltr/commit/025f80696f874a228d113badbdb023e8c21ac555))
* **record:** survive Ctrl-C, start the command after the session exists, reap rings ([#278](https://github.com/dgrauet/smeltr/issues/278)) ([3a74ca4](https://github.com/dgrauet/smeltr/commit/3a74ca4264ff24b5a0f6f91ba4c4327ce4c9b2de))
* **sidecar:** never block, break or change the user's program ([#279](https://github.com/dgrauet/smeltr/issues/279)) ([ab05ec2](https://github.com/dgrauet/smeltr/commit/ab05ec2262435acf8380e5d75c657fc6f7804ea7))

## [0.28.12](https://github.com/dgrauet/smeltr/compare/v0.28.11...v0.28.12) (2026-09-26)


### Bug Fixes

* **hook:** serialize the dealloc swizzle install and give each hooked process its own ring ([#273](https://github.com/dgrauet/smeltr/issues/273)) ([328fc04](https://github.com/dgrauet/smeltr/commit/328fc04b2b5a6be98bdd7785330fb49ff323b4b4))

## [0.28.11](https://github.com/dgrauet/smeltr/compare/v0.28.10...v0.28.11) (2026-09-23)


### Bug Fixes

* **mcp:** page list_sessions and cache settled session summaries ([#262](https://github.com/dgrauet/smeltr/issues/262)) ([86ea96c](https://github.com/dgrauet/smeltr/commit/86ea96cfe91fd88143d78e52418d9d966cfff71f))

## [0.28.10](https://github.com/dgrauet/smeltr/compare/v0.28.9...v0.28.10) (2026-09-23)


### Bug Fixes

* docs and conventions drift ([#245](https://github.com/dgrauet/smeltr/issues/245)), with two sidecar bugs and two drifted lists ([#259](https://github.com/dgrauet/smeltr/issues/259)) ([cef8336](https://github.com/dgrauet/smeltr/commit/cef8336619c537009925b689b41f657cfbfb104f))

## [0.28.9](https://github.com/dgrauet/smeltr/compare/v0.28.8...v0.28.9) (2026-09-23)


### Bug Fixes

* probe drift (hook timestamps, thermal, ps locale, supervision, IOReport stub, …) ([#257](https://github.com/dgrauet/smeltr/issues/257)) ([d295a48](https://github.com/dgrauet/smeltr/commit/d295a4894397980648a6180c97197dc0512b79f3))

## [0.28.8](https://github.com/dgrauet/smeltr/compare/v0.28.7...v0.28.8) (2026-09-23)


### Bug Fixes

* parity between CLI, MCP and TUI (attribution, clamp, degraded, memory, filters, trace) ([#255](https://github.com/dgrauet/smeltr/issues/255)) ([345c622](https://github.com/dgrauet/smeltr/commit/345c622c55adcb84415154f187686f48bee4178f))

## [0.28.7](https://github.com/dgrauet/smeltr/compare/v0.28.6...v0.28.7) (2026-09-23)


### Bug Fixes

* **cli:** write logs to stderr, never onto the MCP JSON-RPC stdout ([#253](https://github.com/dgrauet/smeltr/issues/253)) ([7a1f581](https://github.com/dgrauet/smeltr/commit/7a1f581ea7784fe5963d889c0de3ffb2f7779698))
* crash reports and post-mortems (get_crash_report, routing, rate limit, pid file, flight recorder) ([#252](https://github.com/dgrauet/smeltr/issues/252)) ([3814dc6](https://github.com/dgrauet/smeltr/commit/3814dc6735dc2a9bbf6f8cdc4e6f1b3b4551d859))

## [0.28.6](https://github.com/dgrauet/smeltr/compare/v0.28.5...v0.28.6) (2026-09-23)


### Bug Fixes

* **cli:** resolve sessions by start time and by exact id, not by name ([#250](https://github.com/dgrauet/smeltr/issues/250)) ([6695ecb](https://github.com/dgrauet/smeltr/commit/6695ecbed3bf982defd7b810afdbf6ed5b7d657c)), closes [#241](https://github.com/dgrauet/smeltr/issues/241)

## [0.28.5](https://github.com/dgrauet/smeltr/compare/v0.28.4...v0.28.5) (2026-09-23)


### Bug Fixes

* **probes:** decode mach exceptions at the real offsets and reply to them ([#247](https://github.com/dgrauet/smeltr/issues/247)) ([5a93f96](https://github.com/dgrauet/smeltr/commit/5a93f96b6fc1e7a7ce77b82ff1f3229c2087fe94)), closes [#240](https://github.com/dgrauet/smeltr/issues/240)
* stop smeltr from damaging the traced process ([#246](https://github.com/dgrauet/smeltr/issues/246)) ([2993227](https://github.com/dgrauet/smeltr/commit/2993227a85f85f7ca99446ac16f1327ff490d9bc))

## [0.28.4](https://github.com/dgrauet/smeltr/compare/v0.28.3...v0.28.4) (2026-09-23)


### Bug Fixes

* **cli:** only report daemon start once the socket serves ([#237](https://github.com/dgrauet/smeltr/issues/237)) ([e913e18](https://github.com/dgrauet/smeltr/commit/e913e1849e9a79e7b15ed581186afafe995c97b3)), closes [#236](https://github.com/dgrauet/smeltr/issues/236)

## [0.28.3](https://github.com/dgrauet/smeltr/compare/v0.28.2...v0.28.3) (2026-09-23)


### Bug Fixes

* **cli:** route daemon start/stop through launchd when the agent is installed ([#234](https://github.com/dgrauet/smeltr/issues/234)) ([723c0ad](https://github.com/dgrauet/smeltr/commit/723c0adf7576023b5fab6f23d5bac6486980d0e6))

## [0.28.2](https://github.com/dgrauet/smeltr/compare/v0.28.1...v0.28.2) (2026-08-23)


### Bug Fixes

* **probes:** report real per-process CPU, which top -l 1 never did ([#231](https://github.com/dgrauet/smeltr/issues/231)) ([0427d70](https://github.com/dgrauet/smeltr/commit/0427d700a0f3f8bb43737d6d7152f90f872e15f3)), closes [#217](https://github.com/dgrauet/smeltr/issues/217)

## [0.28.1](https://github.com/dgrauet/smeltr/compare/v0.28.0...v0.28.1) (2026-08-22)


### Bug Fixes

* **probes:** emit one event per crash report, and skip our own aborts ([#228](https://github.com/dgrauet/smeltr/issues/228)) ([29c3b91](https://github.com/dgrauet/smeltr/commit/29c3b91bbc2926a55b09f2a783989ef857f6566b)), closes [#227](https://github.com/dgrauet/smeltr/issues/227)

## [0.28.0](https://github.com/dgrauet/smeltr/compare/v0.27.0...v0.28.0) (2026-08-17)


### Bug Fixes

* consolidate duplicated logic and the defects it hid ([#224](https://github.com/dgrauet/smeltr/issues/224)) ([4bba894](https://github.com/dgrauet/smeltr/commit/4bba8940bad3db571316a9248964446426132a12))

## [0.27.0](https://github.com/dgrauet/smeltr/compare/v0.26.2...v0.27.0) (2026-08-16)


### Features

* **python,cli:** capture a .gputrace around a named scope ([#218](https://github.com/dgrauet/smeltr/issues/218)) ([28806c8](https://github.com/dgrauet/smeltr/commit/28806c812ff42be94dc8f2551f4be9b11c3d5a41))


### Bug Fixes

* **analyzer,cli:** restore English across the repository ([#222](https://github.com/dgrauet/smeltr/issues/222)) ([c7263cf](https://github.com/dgrauet/smeltr/commit/c7263cfce90eba2d6ca29af10444299366ec5248))


### Performance Improvements

* **daemon:** lower the proc probe cadence from 2s to 5s ([#220](https://github.com/dgrauet/smeltr/issues/220)) ([2d7980b](https://github.com/dgrauet/smeltr/commit/2d7980b110fb9c38cef3c260216adcd820518418))

## [0.26.2](https://github.com/dgrauet/smeltr/compare/v0.26.1...v0.26.2) (2026-08-16)


### Bug Fixes

* **hook:** stop the Metal capture off the commit path ([#214](https://github.com/dgrauet/smeltr/issues/214)) ([ba313ad](https://github.com/dgrauet/smeltr/commit/ba313ad26ff3c3bed05754559b7967e1a7c36756))

## [0.26.1](https://github.com/dgrauet/smeltr/compare/v0.26.0...v0.26.1) (2026-08-16)


### Bug Fixes

* **hook:** actually arm the Metal capture, and say it aborts the run ([#212](https://github.com/dgrauet/smeltr/issues/212)) ([9bcb978](https://github.com/dgrauet/smeltr/commit/9bcb978e6e5b0633455b76e5453911b974c99c6b))

## [0.26.0](https://github.com/dgrauet/smeltr/compare/v0.25.1...v0.26.0) (2026-08-16)


### Features

* **analyzer,mcp:** surface the MLX allocator next to the Metal numbers ([#209](https://github.com/dgrauet/smeltr/issues/209)) ([7af99b9](https://github.com/dgrauet/smeltr/commit/7af99b9daae471966b4a511ce067e0db04585d0f))
* **hook,cli,daemon,mcp:** capture a bounded .gputrace on demand ([#210](https://github.com/dgrauet/smeltr/issues/210)) ([d02ed36](https://github.com/dgrauet/smeltr/commit/d02ed367ec062e2ffe797ac6eea47c97bb1906ff))

## [0.25.1](https://github.com/dgrauet/smeltr/compare/v0.25.0...v0.25.1) (2026-08-15)


### Bug Fixes

* **analyzer,cli,mcp:** run the crash-report join on the MCP path too ([#207](https://github.com/dgrauet/smeltr/issues/207)) ([11305f5](https://github.com/dgrauet/smeltr/commit/11305f589a9d4ffc027858f924e24fc997ebc26f))
* **analyzer:** key the memory-death presumption on the exit code ([#205](https://github.com/dgrauet/smeltr/issues/205)) ([28cabb9](https://github.com/dgrauet/smeltr/commit/28cabb9848533ab3818cc94976b89091edf818a9))
* **core,daemon,cli,analyzer:** keep the terminating signal, not just -1 ([#208](https://github.com/dgrauet/smeltr/issues/208)) ([a4d8193](https://github.com/dgrauet/smeltr/commit/a4d81936c223c77a3ed35990d9fb4c53afe652fb))

## [0.25.0](https://github.com/dgrauet/smeltr/compare/v0.24.2...v0.25.0) (2026-08-15)


### Features

* **analyzer,mcp:** say when a session has no instrumentation ([#199](https://github.com/dgrauet/smeltr/issues/199)) ([c14095b](https://github.com/dgrauet/smeltr/commit/c14095bbc5d131055b2711aea75d4e321382f379))
* **probes,analyzer,mcp:** diagnose jetsam kills via phys_footprint ([#200](https://github.com/dgrauet/smeltr/issues/200)) ([ffaed8b](https://github.com/dgrauet/smeltr/commit/ffaed8b7f7a058478cd0aa7df58f7a2f5d6a7a8b))

## [0.24.2](https://github.com/dgrauet/smeltr/compare/v0.24.1...v0.24.2) (2026-07-21)


### Bug Fixes

* **analyzer,mcp:** modernize op-kind resolution and align symbol fallbacks ([#194](https://github.com/dgrauet/smeltr/issues/194)) ([54ee8a8](https://github.com/dgrauet/smeltr/commit/54ee8a8dd6fba9675de250ebf6ff15bbc1e4e182)), closes [#193](https://github.com/dgrauet/smeltr/issues/193)
* **analyzer,mcp:** rebase model-load payload clocks to session timestamps ([#192](https://github.com/dgrauet/smeltr/issues/192)) ([0066428](https://github.com/dgrauet/smeltr/commit/00664288fa9d03f7a0eb8366970c1d7d7c9343e8)), closes [#191](https://github.com/dgrauet/smeltr/issues/191)
* **cli:** doctor no longer reports oslog failed on macOS 26 ([#196](https://github.com/dgrauet/smeltr/issues/196)) ([2c40957](https://github.com/dgrauet/smeltr/commit/2c4095753e56b83f19c6bc559c8ecdaa286a0b3b)), closes [#195](https://github.com/dgrauet/smeltr/issues/195)

## [0.24.1](https://github.com/dgrauet/smeltr/compare/v0.24.0...v0.24.1) (2026-07-21)


### Bug Fixes

* **record,daemon,core:** honor SMELTR_SESSION_INDEX on the record client ([#188](https://github.com/dgrauet/smeltr/issues/188)) ([#189](https://github.com/dgrauet/smeltr/issues/189)) ([002b7f4](https://github.com/dgrauet/smeltr/commit/002b7f482bf85904686d6b9a375c71b63d53171f))

## [0.24.0](https://github.com/dgrauet/smeltr/compare/v0.23.0...v0.24.0) (2026-07-21)


### Features

* **analyzer:** segment memory pressure into dated over-budget windows ([#183](https://github.com/dgrauet/smeltr/issues/183)) ([#184](https://github.com/dgrauet/smeltr/issues/184)) ([511a7cb](https://github.com/dgrauet/smeltr/commit/511a7cb504be8568d32bc82c83328e001cff1a89))
* **cli,mcp,analyzer:** time-resolved memory view ([#182](https://github.com/dgrauet/smeltr/issues/182)) ([#187](https://github.com/dgrauet/smeltr/issues/187)) ([f122d88](https://github.com/dgrauet/smeltr/commit/f122d885b5a629701581ead880e4d638d88d4e97))

## [0.23.0](https://github.com/dgrauet/smeltr/compare/v0.22.0...v0.23.0) (2026-07-19)


### Features

* **analyzer,cli,mcp:** flag Metal-only sessions where the sidecar never attached ([#178](https://github.com/dgrauet/smeltr/issues/178)) ([#179](https://github.com/dgrauet/smeltr/issues/179)) ([51cc8ca](https://github.com/dgrauet/smeltr/commit/51cc8ca9b1dae34f7751a4e2862a1fa18fd27683))

## [0.22.0](https://github.com/dgrauet/smeltr/compare/v0.21.4...v0.22.0) (2026-07-19)


### Features

* **analyzer,cli,mcp:** surface the lazy-eval module attribution gap ([#163](https://github.com/dgrauet/smeltr/issues/163)) ([#175](https://github.com/dgrauet/smeltr/issues/175)) ([17707f7](https://github.com/dgrauet/smeltr/commit/17707f78006e6fd850dd439b8a58d88b445b0e83))

## [0.21.4](https://github.com/dgrauet/smeltr/compare/v0.21.3...v0.21.4) (2026-07-19)


### Bug Fixes

* **cli,analyzer:** flag partial op-level numbers when sampling was disabled ([#165](https://github.com/dgrauet/smeltr/issues/165)) ([#173](https://github.com/dgrauet/smeltr/issues/173)) ([3d13879](https://github.com/dgrauet/smeltr/commit/3d1387952bc92358b54b76a76d17f52e24102f00))

## [0.21.3](https://github.com/dgrauet/smeltr/compare/v0.21.2...v0.21.3) (2026-07-19)


### Bug Fixes

* **cli:** analyze header names the analyzed session, not the event stamps ([#170](https://github.com/dgrauet/smeltr/issues/170)) ([#172](https://github.com/dgrauet/smeltr/issues/172)) ([2c20ab2](https://github.com/dgrauet/smeltr/commit/2c20ab29688d9223c7b0cb904d7f62d4e518cce4))
* **cli:** stale post-mortem no longer shadows a fresher scoped session ([#166](https://github.com/dgrauet/smeltr/issues/166)) ([#169](https://github.com/dgrauet/smeltr/issues/169)) ([d4923c8](https://github.com/dgrauet/smeltr/commit/d4923c8f94cdb828f8f43741054369a46310e9bd))

## [0.21.2](https://github.com/dgrauet/smeltr/compare/v0.21.1...v0.21.2) (2026-07-19)


### Bug Fixes

* **cli:** resolve session names in sessions show ([#164](https://github.com/dgrauet/smeltr/issues/164)) ([#167](https://github.com/dgrauet/smeltr/issues/167)) ([545ff8d](https://github.com/dgrauet/smeltr/commit/545ff8d2985565807fa27f80de992e892f3c8cfe))

## [0.21.1](https://github.com/dgrauet/smeltr/compare/v0.21.0...v0.21.1) (2026-07-16)


### Bug Fixes

* **metal-hook:** align ARC ownership of new* swizzles with the originals ([#161](https://github.com/dgrauet/smeltr/issues/161)) ([9997954](https://github.com/dgrauet/smeltr/commit/9997954bcf3809bb99afeffc1eed48d6752f8e87)), closes [#160](https://github.com/dgrauet/smeltr/issues/160)

## [0.21.0](https://github.com/dgrauet/smeltr/compare/v0.20.1...v0.21.0) (2026-07-16)


### Features

* **analyzer,cli:** join late crash reports into analyze as ROOT CAUSE ([#156](https://github.com/dgrauet/smeltr/issues/156)) ([264763b](https://github.com/dgrauet/smeltr/commit/264763be422d1bc4f4a224e0a96a6382cc3542cc)), closes [#153](https://github.com/dgrauet/smeltr/issues/153)


### Bug Fixes

* **cli,probes:** surface the hardened-child mach-exceptions gap ([#157](https://github.com/dgrauet/smeltr/issues/157)) ([074762b](https://github.com/dgrauet/smeltr/commit/074762b4364f60643637ae345c296e55dc672604)), closes [#152](https://github.com/dgrauet/smeltr/issues/152)
* **daemon,probes:** reap orphaned log stream children at boot ([#159](https://github.com/dgrauet/smeltr/issues/159)) ([e206b76](https://github.com/dgrauet/smeltr/commit/e206b7673d93d89d4ffb0d8f494b879f504f7e85)), closes [#158](https://github.com/dgrauet/smeltr/issues/158)
* **probes:** parse pretty-printed multi-line .ips crash reports ([#154](https://github.com/dgrauet/smeltr/issues/154)) ([1450be5](https://github.com/dgrauet/smeltr/commit/1450be550bda9f7cb7e6c9c26cc031d754bc0088)), closes [#151](https://github.com/dgrauet/smeltr/issues/151)

## [0.20.1](https://github.com/dgrauet/smeltr/compare/v0.20.0...v0.20.1) (2026-07-16)


### Bug Fixes

* **analyzer:** clamp op GPU times to their CB serialization window ([#149](https://github.com/dgrauet/smeltr/issues/149)) ([e524f19](https://github.com/dgrauet/smeltr/commit/e524f19c0c0e2f01fa4299e2d18a81d731d15991)), closes [#146](https://github.com/dgrauet/smeltr/issues/146)
* **analyzer:** render resolved kernel symbols in breakdown tables ([#148](https://github.com/dgrauet/smeltr/issues/148)) ([bad256c](https://github.com/dgrauet/smeltr/commit/bad256cbec3f8185a4141ac5cf2bbdf5ec762bb5)), closes [#147](https://github.com/dgrauet/smeltr/issues/147)

## [0.20.0](https://github.com/dgrauet/smeltr/compare/v0.19.0...v0.20.0) (2026-07-15)


### Features

* **analyzer:** attribute origins CBs to scope windows when no eval window matches ([#141](https://github.com/dgrauet/smeltr/issues/141)) ([832c724](https://github.com/dgrauet/smeltr/commit/832c724ea7a0b905906dfc28a2ac58f4448fab39)), closes [#140](https://github.com/dgrauet/smeltr/issues/140)


### Bug Fixes

* **daemon:** finalize scoped sessions when the record client dies without detaching ([#144](https://github.com/dgrauet/smeltr/issues/144)) ([5602081](https://github.com/dgrauet/smeltr/commit/560208155fd2d707a56050f455d441729f2124aa)), closes [#143](https://github.com/dgrauet/smeltr/issues/143)

## [0.19.0](https://github.com/dgrauet/smeltr/compare/v0.18.0...v0.19.0) (2026-07-15)


### Features

* **analyzer:** attribute CBs to scope windows when no eval window matches ([#134](https://github.com/dgrauet/smeltr/issues/134)) ([3bfb5a3](https://github.com/dgrauet/smeltr/commit/3bfb5a3f644153733a1115ad555cad4c05527d53)), closes [#131](https://github.com/dgrauet/smeltr/issues/131)


### Bug Fixes

* **analyzer:** window gpu_ns sums op times, not overlapping in_flight ([#137](https://github.com/dgrauet/smeltr/issues/137)) ([78235f6](https://github.com/dgrauet/smeltr/commit/78235f6d702ff781d8b59ebf3430eebfebf0f80a)), closes [#136](https://github.com/dgrauet/smeltr/issues/136)
* **cli,daemon:** route markers to the newest recording, add mark --session ([#139](https://github.com/dgrauet/smeltr/issues/139)) ([e30231e](https://github.com/dgrauet/smeltr/commit/e30231e9b78e6a017ed5af9619d7caf32a6d7fb1)), closes [#133](https://github.com/dgrauet/smeltr/issues/133)
* **mcp:** cap and rank find_correlations output; summarize elided kinds ([#138](https://github.com/dgrauet/smeltr/issues/138)) ([d433374](https://github.com/dgrauet/smeltr/commit/d43337490962a17b965c1f118f5f42377aaec461)), closes [#132](https://github.com/dgrauet/smeltr/issues/132)

## [0.18.0](https://github.com/dgrauet/smeltr/compare/v0.17.1...v0.18.0) (2026-07-15)


### Features

* **cli:** --last on memory/export/compare; unify session resolution ([#123](https://github.com/dgrauet/smeltr/issues/123)) ([55ba767](https://github.com/dgrauet/smeltr/commit/55ba767db4861aa84e588c3dc36a93dab573a85a)), closes [#116](https://github.com/dgrauet/smeltr/issues/116)
* **cli,mcp:** smeltr origins --last targets the most recent recording ([#122](https://github.com/dgrauet/smeltr/issues/122)) ([9bef756](https://github.com/dgrauet/smeltr/commit/9bef7569c539ac9c4ded3670f494da11f621dbee))


### Bug Fixes

* **analyzer:** aggregate per-eval timings into one finding ([#129](https://github.com/dgrauet/smeltr/issues/129)) ([f03175a](https://github.com/dgrauet/smeltr/commit/f03175a9da7cbf69639ef1cbd2a72ddbf16d37ef)), closes [#115](https://github.com/dgrauet/smeltr/issues/115)
* **analyzer:** aggregate sampling-disable cycles into one finding per kind ([#121](https://github.com/dgrauet/smeltr/issues/121)) ([6b17239](https://github.com/dgrauet/smeltr/commit/6b17239811aa776c09acffa6eb0a4f1d54e3a9d4))
* **analyzer:** attach MetalCbOps to its own CB lifetime, not a session-wide cb_id index ([#128](https://github.com/dgrauet/smeltr/issues/128)) ([f8f7e21](https://github.com/dgrauet/smeltr/commit/f8f7e212aea91147898036444d1662bda1da2db5)), closes [#127](https://github.com/dgrauet/smeltr/issues/127)
* **daemon:** panic hook flushes black box before any console output ([#117](https://github.com/dgrauet/smeltr/issues/117)) ([90d1003](https://github.com/dgrauet/smeltr/commit/90d1003d4ef7a432be1363ed31c94ff8f8ee8e3b)), closes [#111](https://github.com/dgrauet/smeltr/issues/111)
* **metal-hook,analyzer:** sampling backoff retry + degradation findings ([#119](https://github.com/dgrauet/smeltr/issues/119)) ([0e5bcb9](https://github.com/dgrauet/smeltr/commit/0e5bcb98250ce39045ff06bc4fa2eba5586c1205)), closes [#113](https://github.com/dgrauet/smeltr/issues/113)
* **metal-hook:** dedupe the two commit interception points ([#124](https://github.com/dgrauet/smeltr/issues/124)) ([c4c6eb0](https://github.com/dgrauet/smeltr/commit/c4c6eb0e878bd990541fb755a9227a902aa74964)), closes [#112](https://github.com/dgrauet/smeltr/issues/112)
* **metal-hook:** pro-rata window excludes queue wait via per-queue serialization clamp ([#126](https://github.com/dgrauet/smeltr/issues/126)) ([ba65635](https://github.com/dgrauet/smeltr/commit/ba6563522eafab2cedde814cd4a43612907abe96)), closes [#125](https://github.com/dgrauet/smeltr/issues/125)
* **metal-ring,probes:** serialize ring writes, 16-byte alignment, self-healing reader ([#118](https://github.com/dgrauet/smeltr/issues/118)) ([052c3ae](https://github.com/dgrauet/smeltr/commit/052c3aeed6003107a619b518785e206095b2c4fd)), closes [#113](https://github.com/dgrauet/smeltr/issues/113)
* **tui,daemon:** reconnect to the daemon with a visible banner instead of freezing ([#130](https://github.com/dgrauet/smeltr/issues/130)) ([2ef6a29](https://github.com/dgrauet/smeltr/commit/2ef6a29e560733b8a69714f5e5370992c18e4245)), closes [#114](https://github.com/dgrauet/smeltr/issues/114)

## [0.17.1](https://github.com/dgrauet/smeltr/compare/v0.17.0...v0.17.1) (2026-07-14)


### Bug Fixes

* **tui:** gauge shows h:mm:ss past one hour and ■ at end of timeline ([#106](https://github.com/dgrauet/smeltr/issues/106)) ([6f56435](https://github.com/dgrauet/smeltr/commit/6f5643589477a7882e442baeda2cb7f67b3d4be3))

## [0.17.0](https://github.com/dgrauet/smeltr/compare/v0.16.0...v0.17.0) (2026-07-14)


### Features

* **mcp:** resources/list_changed capability + per-connection session watcher ([e28afaf](https://github.com/dgrauet/smeltr/commit/e28afaf3a8058a5e25360ea60e700c57046d56bb))
* **mcp:** resources/list_changed notifications ([b7c92c8](https://github.com/dgrauet/smeltr/commit/b7c92c83608f42ca5cdc8e9846b1f4323dc64d9e))

## [0.16.0](https://github.com/dgrauet/smeltr/compare/v0.15.0...v0.16.0) (2026-07-14)


### Features

* **mcp:** advertise resource templates via resources/templates/list ([f38cb40](https://github.com/dgrauet/smeltr/commit/f38cb40cea92e091d3182c5e9e34121d168b8556))
* **mcp:** resource templates + lightweight session views ([0f44fee](https://github.com/dgrauet/smeltr/commit/0f44fee7c91296bc6cd3f35434c9424f95dbbc21))
* **mcp:** session resource views (metadata/summary) + template data ([7e30188](https://github.com/dgrauet/smeltr/commit/7e3018807b013598cf265172c8b3c005114d4da0))

## [0.15.0](https://github.com/dgrauet/smeltr/compare/v0.14.1...v0.15.0) (2026-07-13)


### Features

* **cli:** smeltr mcp --http — streamable HTTP transport flag + docs ([6f8eea3](https://github.com/dgrauet/smeltr/commit/6f8eea34bc1bc5eb5dc1b8123794c376d279751f))
* **mcp,cli:** streamable HTTP transport — smeltr mcp --http (loopback-only) ([5687ea0](https://github.com/dgrauet/smeltr/commit/5687ea04e11fd3a5c5d29ce3ea22b99e49c2b07d))
* **mcp:** http feature scaffold + loopback-only bind guard ([c69d11d](https://github.com/dgrauet/smeltr/commit/c69d11d13ca5f33399720ee9789cb51df7dddb38))
* **mcp:** streamable HTTP transport on /mcp (loopback-only) ([5920d6a](https://github.com/dgrauet/smeltr/commit/5920d6a86d17d765147c6687cae6d39f92535278))

## [0.14.1](https://github.com/dgrauet/smeltr/compare/v0.14.0...v0.14.1) (2026-07-13)


### Bug Fixes

* **cli:** RAII daemon guard in e2e tests — no leaks, generous socket wait ([#97](https://github.com/dgrauet/smeltr/issues/97)) ([7339bb8](https://github.com/dgrauet/smeltr/commit/7339bb810cbeabf27529d73c76a34545806c636b))

## [0.14.0](https://github.com/dgrauet/smeltr/compare/v0.13.1...v0.14.0) (2026-07-13)


### Features

* **tui,cli:** wire replay mode through ScrubState (true pause + seeking) ([0f9a5c3](https://github.com/dgrauet/smeltr/commit/0f9a5c304fcc5a662d381de45e9c70232ffd8034))
* **tui:** replay scrub gauge in the title bar ([8bb369c](https://github.com/dgrauet/smeltr/commit/8bb369c0d27afe6aab076588cc50f98459ff3959))
* **tui:** replay scrubbing — seek, true pause, progress gauge ([56d3bd4](https://github.com/dgrauet/smeltr/commit/56d3bd419a198cd653ae4251a91a8b4830ea512f))
* **tui:** scrub keys (seek/home/end) and virtual-clock replay loop ([8d543a8](https://github.com/dgrauet/smeltr/commit/8d543a8be55a48453fcb988dc6b626416b08b40d))
* **tui:** ScrubState — pure virtual-clock timeline for replay ([98aa9da](https://github.com/dgrauet/smeltr/commit/98aa9dae563f422ed4d565e9835b021ef87fb2cd))
* **tui:** UiState::rebuild for scrub rewinds ([9f9f0ca](https://github.com/dgrauet/smeltr/commit/9f9f0ca76affb67eab8796f761bae5418ab49dbf))


### Bug Fixes

* **tui:** fold events on speed-0 launch; make clamped seek-back idempotent ([0454590](https://github.com/dgrauet/smeltr/commit/04545909e700f29b4a99042f218194a57072921e))
* **tui:** keep scrub cursor in sync on clamped seek-back ([ba8bb7d](https://github.com/dgrauet/smeltr/commit/ba8bb7db1ae5db9d4edf3799b7fa260b60302305))

## [0.13.1](https://github.com/dgrauet/smeltr/compare/v0.13.0...v0.13.1) (2026-07-13)


### Bug Fixes

* **daemon:** harden startup and recovery paths ([#91](https://github.com/dgrauet/smeltr/issues/91)) ([#93](https://github.com/dgrauet/smeltr/issues/93)) ([01ba7de](https://github.com/dgrauet/smeltr/commit/01ba7de0b790596e9a6f21a3766d0439c8af1aa2))

## [0.13.0](https://github.com/dgrauet/smeltr/compare/v0.12.0...v0.13.0) (2026-07-13)


### Features

* **core:** additive SessionMetadata.end_reason + public write_metadata ([2f6f6b7](https://github.com/dgrauet/smeltr/commit/2f6f6b7485802285c701bdcd990efcf703b4ea49))
* **daemon:** black-box panic flush + boot-time crash recovery ([7b4e4ff](https://github.com/dgrauet/smeltr/commit/7b4e4ff03ea013391c9ebdaee4201aeb8da30250))
* **daemon:** black-box panic hook (post-mortem dump + try-flush + abort) ([eef62c6](https://github.com/dgrauet/smeltr/commit/eef62c6249da95afdb25322e9e4507d6e6a87b0b))
* **daemon:** boot-time recovery of orphaned sessions ([986a19a](https://github.com/dgrauet/smeltr/commit/986a19a4abec5ccf4f276cb929c8930065188065))
* **daemon:** DaemonPanic trigger reason + flush_post_mortem_events ([fe948e1](https://github.com/dgrauet/smeltr/commit/fe948e139bbcdce51b4d8fe4516017b82e313361))
* **daemon:** panic-safe FlightRecorder::try_snapshot ([fdb624e](https://github.com/dgrauet/smeltr/commit/fdb624ee48818142091fcc12c30e1b09f1d2bfd8))
* **daemon:** panic-safe try_flush / try_flush_all ([9e67161](https://github.com/dgrauet/smeltr/commit/9e67161c77a177dde5e5385cc23ec9ad77e58589))
* **daemon:** wire panic hook, boot recovery and SMELTR_TEST_PANIC_MS ([1da201e](https://github.com/dgrauet/smeltr/commit/1da201e404adfd75b10ef62f1df863c5ba765b28))

## [0.12.0](https://github.com/dgrauet/smeltr/compare/v0.11.0...v0.12.0) (2026-06-23)


### Features

* **core,mcp:** format-aware reader + read_events_filtered; query_events uses the footer index ([67110d7](https://github.com/dgrauet/smeltr/commit/67110d7e2fb574e09ab17589893c6be028cd5152))
* **core:** chunked session container codec (chunked.rs) ([7d04989](https://github.com/dgrauet/smeltr/commit/7d04989f6d1d6f42dafa53097368cfe4329f909f))
* **core:** opt-in chunked session format with (source, t_bucket) index ([69bfd4d](https://github.com/dgrauet/smeltr/commit/69bfd4ddb6006551f88b7cd6d1a2979557076bb9))
* **core:** opt-in chunked SessionWriter (SMELTR_SESSION_INDEX) with seal-on-flush ([a01605c](https://github.com/dgrauet/smeltr/commit/a01605cc5e5bd02133306070a3f3958e59403ec8))
* **core:** pin Source discriminants with repr(u8) + as_u8 for the chunk bitmap ([c764cbb](https://github.com/dgrauet/smeltr/commit/c764cbb314419a0dc184324b891d13f8a0bfdd7b))
* **core:** shared EventFilter (source/time/payload_kind) + chunk_overlaps ([73a2121](https://github.com/dgrauet/smeltr/commit/73a2121f448f136e942dd496e0613ab40ce95a3a))

## [0.11.0](https://github.com/dgrauet/smeltr/compare/v0.10.0...v0.11.0) (2026-06-23)


### Features

* **analyzer:** apply_op_group_by for per-node kind regrouping of the breakdown tree ([1770ce5](https://github.com/dgrauet/smeltr/commit/1770ce5e14df0417cc915cbe0413c0a85fdf64ce))
* group_by="kind" on the inference breakdown tree ([e438a7b](https://github.com/dgrauet/smeltr/commit/e438a7bbece4933030b064577c2ca4f3de78a2ea))
* **mcp,cli:** group_by=kind on the inference breakdown tree ([00c546b](https://github.com/dgrauet/smeltr/commit/00c546baa5bc888f4396b1b2e61f9cc166ddc443))
* **tui:** [/] key filters the Notices feed ([048f9ec](https://github.com/dgrauet/smeltr/commit/048f9ec99b93b17beb9a520be1deb88d6db5dbb2))
* **tui:** [s] key snapshots UiState to JSON ([c483b1f](https://github.com/dgrauet/smeltr/commit/c483b1fb3c353bf75b4a6d4323fc8f27283a9710))
* **tui:** / key filters the Notices feed (input mode) ([0853003](https://github.com/dgrauet/smeltr/commit/08530033f6eb57eed03d7622a86b15d464aaef61))
* **tui:** RenderOverlay + matches_filter for Notices filtering ([4812656](https://github.com/dgrauet/smeltr/commit/4812656580945730f103331da6941c0af8052db3))
* **tui:** s key snapshots UiState to JSON with status feedback ([ff8ca13](https://github.com/dgrauet/smeltr/commit/ff8ca13d6958a6bf6a31b3a1363fdfbbf027adbc))
* **tui:** UiState snapshot-to-JSON helpers ([2f906cc](https://github.com/dgrauet/smeltr/commit/2f906ccb3a754dfe6a94eb49603ed3af8052fdcc))


### Bug Fixes

* **tests:** spawn bins via CARGO_BIN_EXE_* instead of nested cargo build ([a0e2e96](https://github.com/dgrauet/smeltr/commit/a0e2e968c5f5c34efeb6c3c14eb14adc4af2fb07))
* **tests:** use CARGO_BIN_EXE_* instead of nested cargo build (fixes workspace test hang) ([8c9f612](https://github.com/dgrauet/smeltr/commit/8c9f612503e06d2417165777f18172e345cea5c0))

## [0.10.0](https://github.com/dgrauet/smeltr/compare/v0.9.0...v0.10.0) (2026-06-22)


### Features

* **analyzer:** chrome-trace counters for system metrics ([18e8852](https://github.com/dgrauet/smeltr/commit/18e88520ea152388a26a3cc4ad673e06acc4ebbd))
* **analyzer:** chrome-trace counters for VM/thermal/IOReport system metrics ([0768a2c](https://github.com/dgrauet/smeltr/commit/0768a2c92aed128e79bfc8982accdff5ecb5d51a))
* **analyzer:** shared aggregate_ops_flat with group-by name|kind ([6d1d84d](https://github.com/dgrauet/smeltr/commit/6d1d84dec96041424f19f12abae4f3f279458152))
* group_by="kind" for op summary (flat GPU ops) ([ce2e291](https://github.com/dgrauet/smeltr/commit/ce2e2913869ddcff669014b509536b0b89cd49b0))
* **mcp,cli:** group_by name|kind on op summary ([7439891](https://github.com/dgrauet/smeltr/commit/74398915fd3410bf3bb532a7b009f5e811f631de))


### Bug Fixes

* **mcp,analyzer:** clarify op_summary description + cover render kind mode ([e43c175](https://github.com/dgrauet/smeltr/commit/e43c17503f05e4e63c370293547e91f33726380b))

## [0.9.0](https://github.com/dgrauet/smeltr/compare/v0.8.0...v0.9.0) (2026-06-22)


### Features

* **analyzer:** memory-pressure rule + gpu_memory chrome-trace counter ([7ed4f41](https://github.com/dgrauet/smeltr/commit/7ed4f418abc15c3b58921099468341032853895f))
* **analyzer:** memory-pressure rule + gpu_memory counter ([35c93d8](https://github.com/dgrauet/smeltr/commit/35c93d8564639b2edc699ef37911c3cb8c8a0346))

## [0.8.0](https://github.com/dgrauet/smeltr/compare/v0.7.0...v0.8.0) (2026-06-20)


### Features

* **cli:** smeltr tail — NDJSON bus stream with per-session gap detection ([5d97453](https://github.com/dgrauet/smeltr/commit/5d97453830dc813d06b56b331c65baaeb693d265))
* **cli:** smeltr tail — real-time NDJSON event stream (Approach B) ([7550260](https://github.com/dgrauet/smeltr/commit/7550260dbc2cebae358784d579f92c26f68c5f83))
* **daemon:** reusable subscribe_events bus client ([dff4b57](https://github.com/dgrauet/smeltr/commit/dff4b57640d224fec85d3baab4a7fe2c4d26701c))
* **mcp:** subscribe_live delta core (cursor mechanics + payload counts) ([f5f01c0](https://github.com/dgrauet/smeltr/commit/f5f01c026d95547b7c1e80d5cfec7b085177d4a3))
* **mcp:** subscribe_live GPU/top-ops/memory/model-load rollups ([c5fed21](https://github.com/dgrauet/smeltr/commit/c5fed21e8488e6d6b4fd2de2c36195d3e2de3563))
* **mcp:** subscribe_live I/O shell + live-session resolver ([f775417](https://github.com/dgrauet/smeltr/commit/f775417b26c64e90b7ceea5f80f6e63bd72238d1))
* **mcp:** subscribe_live live-tail delta tool ([3a9a543](https://github.com/dgrauet/smeltr/commit/3a9a543753aac46f89c3bc3c53081d0e741a2c8c))
* **mcp:** wire subscribe_live into dispatch and list_tools ([a641eab](https://github.com/dgrauet/smeltr/commit/a641eab2a7e7edeef619d62939607b735bef869e))


### Bug Fixes

* **cli:** smeltr tail SeqTracker ignores seq regression without false gap ([9b8ac8b](https://github.com/dgrauet/smeltr/commit/9b8ac8b9199d5ae7a296a86b8e16316bcf853238))
* **mcp:** return full-UUID session_id and resolve it in resolve_session ([65b2789](https://github.com/dgrauet/smeltr/commit/65b2789b4437802abe24599ee94c99afedd57445))
* **mcp:** subscribe_live memory must scan full history, not events[..cursor] ([c381d47](https://github.com/dgrauet/smeltr/commit/c381d47f496a3641e58619e37679292e7e018845))

## [0.7.0](https://github.com/dgrauet/smeltr/compare/v0.6.0...v0.7.0) (2026-05-21)


### Features

* ModelUnload tracking, per-model stacked area, and analyzer refinement ([#62](https://github.com/dgrauet/smeltr/issues/62)) ([f8b8510](https://github.com/dgrauet/smeltr/commit/f8b8510e2ac3e6c9bd8b2f48e94e4b9f95e979e1))

## [0.6.0](https://github.com/dgrauet/smeltr/compare/v0.5.0...v0.6.0) (2026-05-20)


### Features

* chrome-trace counters + MCP get_model_loads tool (PR3/3) ([#60](https://github.com/dgrauet/smeltr/issues/60)) ([4e4fb98](https://github.com/dgrauet/smeltr/commit/4e4fb98c8aa5016019785e08eeac7d4d9c2fd1b2))
* ModelLoad event + sidecar + duplicate-load analyzer (PR1/3) ([#57](https://github.com/dgrauet/smeltr/issues/57)) ([855782a](https://github.com/dgrauet/smeltr/commit/855782a7ebfc13a6ba02bca8b5b1fb421d89089d))
* **tui:** Models view with cumulative GPU memory + stable colors (PR2/3) ([#59](https://github.com/dgrauet/smeltr/issues/59)) ([7e1e395](https://github.com/dgrauet/smeltr/commit/7e1e39528d4250c83add37cf7dc2d5d0b67a96a1))

## [0.5.0](https://github.com/dgrauet/smeltr/compare/v0.4.1...v0.5.0) (2026-05-20)


### Features

* **mcp,cli:** field-filter for get_inference_breakdown and smeltr breakdown ([#50](https://github.com/dgrauet/smeltr/issues/50)) ([34a6b42](https://github.com/dgrauet/smeltr/commit/34a6b42cd1fa8b0608f51a8347d9f78a84630e79))
* structured fields on smeltr.mark (replace JSON-in-label) ([#52](https://github.com/dgrauet/smeltr/issues/52)) ([a38921a](https://github.com/dgrauet/smeltr/commit/a38921a4e8019fbd863f0cd1919a8ea70b3d891b))
* **tui:** surface scope fields + symbol/kind in breakdown view ([#53](https://github.com/dgrauet/smeltr/issues/53)) ([51924bc](https://github.com/dgrauet/smeltr/commit/51924bc45f9fc21c0c54f15ee8bf2ab2cc3dadd8))

## [0.4.1](https://github.com/dgrauet/smeltr/compare/v0.4.0...v0.4.1) (2026-05-20)


### Bug Fixes

* surface scope **fields end-to-end + per-scope mem samples ([#46](https://github.com/dgrauet/smeltr/issues/46) [#47](https://github.com/dgrauet/smeltr/issues/47)) ([#48](https://github.com/dgrauet/smeltr/issues/48)) ([6226744](https://github.com/dgrauet/smeltr/commit/622674451080c4feedfaa5d591d527e8ae498c0e))

## [0.4.0](https://github.com/dgrauet/smeltr/compare/v0.3.4...v0.4.0) (2026-05-20)


### Features

* scope(name, **fields) structured metadata ([#43](https://github.com/dgrauet/smeltr/issues/43)) ([#44](https://github.com/dgrauet/smeltr/issues/44)) ([e18e2a1](https://github.com/dgrauet/smeltr/commit/e18e2a15db29c3c2642d2772809eda25ab0e2909))

## [0.3.4](https://github.com/dgrauet/smeltr/compare/v0.3.3...v0.3.4) (2026-05-20)


### Bug Fixes

* **analyzer:** 500ms async-grace for dispatch_origins and memory ([#38](https://github.com/dgrauet/smeltr/issues/38) [#40](https://github.com/dgrauet/smeltr/issues/40)) ([#41](https://github.com/dgrauet/smeltr/issues/41)) ([947ee99](https://github.com/dgrauet/smeltr/commit/947ee99dda3cd9a133aec23d3d8203510a4ddaca))

## [0.3.3](https://github.com/dgrauet/smeltr/compare/v0.3.2...v0.3.3) (2026-05-19)


### Bug Fixes

* name propagation for scoped sessions ([#31](https://github.com/dgrauet/smeltr/issues/31) Gap 3) ([#36](https://github.com/dgrauet/smeltr/issues/36)) ([6212fca](https://github.com/dgrauet/smeltr/commit/6212fca59a865068fed10b66f910b4d1b60d91cd))

## [0.3.2](https://github.com/dgrauet/smeltr/compare/v0.3.1...v0.3.2) (2026-05-19)


### Bug Fixes

* scope-token routing for [#31](https://github.com/dgrauet/smeltr/issues/31) Gap 1 ([#34](https://github.com/dgrauet/smeltr/issues/34)) ([bd408c5](https://github.com/dgrauet/smeltr/commit/bd408c544cfb89d1dd9e9570ab0a88f10791efca))

## [0.3.1](https://github.com/dgrauet/smeltr/compare/v0.3.0...v0.3.1) (2026-05-19)


### Bug Fixes

* **release-please:** switch to simple type to handle Cargo workspace inheritance ([#30](https://github.com/dgrauet/smeltr/issues/30)) ([5d2b32c](https://github.com/dgrauet/smeltr/commit/5d2b32cd29cdf6883e41639a9cfe1a045ff5ed5d))

## [Unreleased]

## [0.3.0] - 2026-05-19

Closes #19 — Python-driven profiling enablement. All 7 gaps from the original issue shipped.

### Added

- **Python scopes** (#20) — `smeltr.scope("name")` context manager + decorator for semantic GPU-time attribution. Piggy-backs on existing `mlx.nn.Module` plumbing; zero Rust-side changes.
- **Symbolic kernel names** (#21) — `OpSample.symbol` (e.g. `gemm_t_n_bf16_64_64_32`) captured at PSO creation via `MTLDevice newComputePipelineStateWithFunction:`; analyzer `op_kinds::resolve_kind` maps to canonical names (`Matmul`, `ScaledDotProductAttention`, …).
- **Session naming** (#22) — `SMELTR_SESSION_NAME` env var + `smeltr record --name <NAME>` CLI flag; accepted as an alias by every CLI/MCP session arg (most-recent-wins on collision).
- **Structured export** (#23) — `smeltr.export()` (Python), `smeltr export` (CLI), `export_session` (MCP) producing chrome-trace JSON (chrome://tracing / Perfetto / Speedscope) or raw JSON. 3 swimlanes: Python scopes, Metal CBs, Kernels.
- **Semantic compare diff** (#24) — `compare_sessions` MCP tool + `smeltr compare` CLI surface scope deltas, op-kind deltas, scopes-only-in-A/B.
- **Metal memory tracking** (#25) — `MTLDevice.currentAllocatedSize` sampled at every CB committed/completed; new `Payload::MetalDeviceMemSample`, analyzer `memory.rs`, `get_memory_breakdown` MCP tool, `smeltr memory` CLI, `memory_deltas` in `compare_sessions`. Useful for debugging watchdog OOMs.
- **Python dispatch origins** (#26) — `SMELTR_STACK_CAPTURE=1` opt-in; captures top 3 non-smeltr Python frames at each `mx.eval`. New `MlxEvalEntered.stack_frames`, analyzer `dispatch_origins.rs`, `get_dispatch_origins` MCP tool, `smeltr origins` CLI, `origin_deltas` in `compare_sessions`. Reveals "this Matmul came from `attention.py:127`".

### Documentation

- `CLAUDE.md` (#27): patterns rediscovered across the 7 PRs (additive serde, ring wire format coordination, session resolver, MCP/CLI registration patterns, CI gotchas).
- `docs/usage.md` (#28): per-feature subsections + MCP tool catalog + worked agent workflow.
- MCP server `with_instructions` (#28): expanded from one sentence to a full tool taxonomy.

### Internal

- Ring `RING_VERSION` bumped 1 → 2 (#21 symbolic kernel names) → 3 (#25 device memory samples).
- `compare_sessions` `Response` now has 4 additive vec fields (`scope_deltas`, `op_deltas`, `memory_deltas`, `origin_deltas`) — backward-compat via `#[serde(default, skip_serializing_if = "Vec::is_empty")]`.

## [0.2.0] - 2026-05-17

### Added

- **Per-module GPU time breakdown** for MLX inference (`smeltr breakdown
  [<id>|--last]`). Python sidecar emits `ModuleEntered`/`ModuleReturned`
  events around every `mlx.nn.Module.__call__`; `MlxEvalEntered` now
  carries a `module_stack` snapshot of active call ids. Analyzer
  correlates command-buffer `in_flight_ns` to the leaf module on the
  active stack at MLX eval time.
- **Per-op GPU attribution under each module leaf**, surfaced as
  indented `└ op:K_<pso>_<tg>` lines in the breakdown table.
  Kernels are identified by their `MTLComputePipelineState` pointer
  plus threadgroup-dim signature (MLX does not emit `pushDebugGroup`
  consistently, so semantic names like "Matmul" are not recoverable
  this way). Per-encoder timing via
  `MTLCounterSamplingPointAtStageBoundary` when supported, with a
  pro-rata fallback over the CB's `in_flight_ns` otherwise. Time within
  an encoder is split pro-rata by dispatch count.
- **`smeltr breakdown` flags**: `--top-ops N` (default 5),
  `--no-ops`, `--ops-flat`, plus `--flamegraph <out.svg>` (folded-stack
  flamegraph via the `inferno` crate) and `--chrome-trace <out.json>`
  (Chrome Trace Event Format, viewable in Perfetto and Speedscope).
- **Scoped sessions** per `smeltr record` invocation. The daemon's
  ambient session stays running across all processes; each `smeltr
  record` opens its own session keyed by child PID and routes only
  that process's events into it. `smeltr breakdown --last` defaults
  to the most-recent scoped session; `--include-ambient` opts back to
  the legacy behavior.
- **Python auto-attach** for `smeltr record`. A `.pth` file in
  site-packages triggers `smeltr.attach()` + `decorate_eval()` on
  `import smeltr` when `SMELTR_AUTOLOAD=1` is set (which `smeltr
  record` sets for the child). Unrelated Python processes (pytest,
  notebooks) are unaffected.
- **TUI Notices panel** (renamed from "Log feed"). Surfaces incidents
  (`MetalCbWarning`, `MlxPanicTriggered`), probe-health degradations,
  `smeltr mark`s, and crash-report emissions in one place. Breakdown
  view also gains an op side panel on the selected module (toggled by
  `O`).
- **MCP**: new `get_inference_breakdown` tool returning the
  `ModuleBreakdown` tree with `include_ops` / `top_ops_per_leaf`
  filters; new `get_op_summary` tool for flat cross-module aggregation
  by kernel signature.
- **Kill switches**: `SMELTR_HOOK_NO_OPS=1` disables op-level capture
  in the metal-hook (CB-level capture stays active); the existing
  `SMELTR_HOOK_DISABLE=1` continues to disable the hook entirely.
- **Periodic ticks→ns recalibration** opt-in via
  `SMELTR_HOOK_RECALIBRATE_SEC=<n>`. Re-samples the device CPU/GPU
  tick ratio every N seconds and updates via EMA (alpha=0.2). Useful
  on multi-hour sessions where thermal drift moves the ratio.
  Sanity-rejected samples emit a throttled `MetalHookSkipped`
  diagnostic. Off by default.
- **Per-dispatch GPU timing on M3+** opt-in via
  `SMELTR_HOOK_DISPATCH_BOUNDARY=1` (when the device exposes
  `MTLCounterSamplingPointAtDispatchBoundary`). Replaces the
  encoder-level + pro-rata-within-encoder attribution with exact
  per-dispatch ns. Auto-falls-back to stage-boundary on M1/M2 or on
  sustained sample-buffer alloc failure.
- **MTL4 ML encoder visibility** opt-in via `SMELTR_HOOK_ML_ENCODER=1`
  (macOS 26). Swizzles only `dispatchNetworkWithIntermediatesHeap:`
  on `_MTL4MachineLearningCommandEncoder` (and Debug/Tools variants);
  `setPipelineState:` is deliberately not touched. Dispatches show up
  as `K_MLNet_<encoder_addr>` in the op breakdown.
- **Live hot-kernels TUI panel**: press `K` in `smeltr tui` to toggle
  a top-5 rolling-window (30s) panel that aggregates `MetalCbOps` by
  signature and sorts by `gpu_ns`. Off by default; not part of the
  Tab focus cycle; no layout impact when hidden.

### Changed

- Metal-hook constructor eagerly swizzles the three concrete encoder
  classes MLX instantiates on macOS 14/26 + Apple Silicon
  (`AGXG14XFamilyComputeContext`,
  `AGXG14XFamilyComputeContext_mtlnext`, `_MTL4ComputeCommandEncoder`)
  to track dispatch / pipeline state per encoder. Debug/Tools/ML
  encoder classes are deliberately not swizzled — they crash on
  method-IMP replacement.
- Analyzer applies a 500 ms async-grace window on `MlxEvalReturned`
  intervals so command buffers committed after the MLX eval returns
  (lazy materialization) still attribute to the originating eval call.

## [0.1.0] - 2026-05-14

### Added

- Rust workspace with foundational crates: `smeltr-core` (event model + zstd
  session writer/reader), `smeltr-daemon` (Unix socket server, bus, flight
  recorder, post-mortem triggers), `smeltr-cli` (`smeltr` binary).
- 7 system probes: `vm`, `proc`, `thermal`, `ioreport`, `oslog`,
  `mach-exceptions` (with full trailer decode), `crash-reports`.
- Metal hook dylib (ObjC++) injected via `DYLD_INSERT_LIBRARIES`: swizzles
  `MTLDevice`/`MTLCommandQueue`/`MTLCommandBuffer`/`MTLHeap`/`MTLBuffer`/
  `MTLTexture` lifecycle methods. macOS >= 14 required (auto-skips on older
  versions, emits `MetalHookSkipped`).
- `smeltr-analyzer` deterministic rules: `MetalErrorRule` (names kIOGPU
  error codes, elevates known watchdog codes to RootCause), `QueueDepthRule`,
  `MlxTimingRule`, `SystemPressureRule`.
- Python sidecar (`python/smeltr/`): `attach`/`detach`/`session`/`mark`,
  `mx.eval` tracing via `decorate_eval`, `mx.metal` memory polling,
  weakref-based `mx.array` tracking, `snapshot`, `panic_on` watchdog,
  shutdown hooks (`atexit`/`SIGTERM`/`sys.excepthook`).
- TUI (ratatui, `smeltr tui` live + `smeltr sessions open <id>` replay)
  with 5 panels: Timeline / Metal CBs / Memory / MLX sidecar / System pressure
  plus log feed.
- MCP server (`smeltr mcp`, rmcp 1.7 stdio) with 7 tools: `list_sessions`,
  `get_session_summary`, `query_events`, `find_correlations`,
  `get_crash_report`, `get_metal_cb_history`, `compare_sessions`. Each session
  exposed as `smeltr://session/<dir_name>` resource.
- CLI: `smeltr daemon {start,stop,status}`, `smeltr mark`, `smeltr sessions
  {ls,show,open}`, `smeltr doctor`, `smeltr record`, `smeltr analyze`,
  `smeltr tui`, `smeltr mcp`.

[Unreleased]: https://github.com/dgrauet/smeltr/compare/v0.2.0...HEAD
[0.2.0]: https://github.com/dgrauet/smeltr/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/dgrauet/smeltr/releases/tag/v0.1.0
