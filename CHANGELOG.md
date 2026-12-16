# Changelog

Every release of Game Stream, newest first. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and versions
follow [Semantic Versioning](https://semver.org/).

## [Unreleased]

### Added

- The app's skeleton: the start screen (adding a PC asks for its address),
  the controllers the app has, headless runs for tests and screenshots,
  CI, and releases to ghcr.io as a signed OCI artifact.
- moonlight-common-c, the Moonlight protocol library, built into the app
  statically with expat and OpenSSL (`moonlight-sys`).
