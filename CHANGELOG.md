# Changelog

## [0.3.0](https://github.com/kennethlieyanto/abmx/compare/v0.2.0...v0.3.0) (2026-12-03)


### Features

* relative since windows and statement message skip ([8b93d56](https://github.com/kennethlieyanto/abmx/commit/8b93d56d121bc1847ecd197db8fdad84d9475fb3))

## [0.2.0](https://github.com/kennethlieyanto/abmx/compare/v0.1.0...v0.2.0) (2026-11-30)


### ⚠ BREAKING CHANGES

* **parser:** parser.rhai is no longer loaded; rename it to parser.lua, port the script to Lua, and set api = 2.

### Features

* make abmx auth login can recognize both abmx export format or gcp client secret json ([e74aa74](https://github.com/kennethlieyanto/abmx/commit/e74aa74673fdb6736f439f278b6a187ee21736e7))
* **parser:** replace Rhai with Lua ([489db12](https://github.com/kennethlieyanto/abmx/commit/489db12dbd2dc00002afa565c6b1c83b55fe27a2))
* **status:** mirror statements routes and fail unconfigured labels ([458f1cf](https://github.com/kennethlieyanto/abmx/commit/458f1cfd7678057cb03aecb98cc31c37ba9f5f38))


### Bug Fixes

* **actual:** flush large helper responses ([6b81825](https://github.com/kennethlieyanto/abmx/commit/6b818250f214d2416e7a39e0653a35c1e1dc03b2))
* **config:** stop reading ./abmx.toml ([10d8e18](https://github.com/kennethlieyanto/abmx/commit/10d8e18d5a28c14ee5dc53cdd59679f6bff5317b))

## 0.1.0 (2026-11-23)


### Features

* **auth:** fall back to the paste flow when no browser opens ([b75b02e](https://github.com/kennethlieyanto/abmx/commit/b75b02e0dc5506a25bebd1f89272e3b2da68e0f8))
* **authoring:** split parser skills by kind and streamline setup ([403b90f](https://github.com/kennethlieyanto/abmx/commit/403b90f6051b605dba5143b36f5a76bbb00a598e))
* parser authoring uses rhai instead of toml ([b55345e](https://github.com/kennethlieyanto/abmx/commit/b55345e9b5c8b26830c6e0246c9aece39e6b25d2))
* **release:** add curl installer and release-please automation ([a472a6a](https://github.com/kennethlieyanto/abmx/commit/a472a6abb750a7dae7aeb906ed6e182490e7a372))
