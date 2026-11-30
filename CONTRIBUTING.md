# Contributing to LibreTab

Repository: https://github.com/shubk7/LibreTab

Thanks for your interest. LibreTab is pre-alpha, so the best way to help right now is feedback on the design docs, testing on different hardware, and small, focused contributions.

## Before you start

- Read [docs/SCOPE.md](docs/SCOPE.md) and [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).
- For anything bigger than a small fix, open an issue (or a discussion) first so we can agree on the approach. Architecture changes go through an ADR in [docs/DECISIONS.md](docs/DECISIONS.md).
- Security problems: do **not** open a public issue. See [SECURITY.md](SECURITY.md).

## Setting up

```
git clone https://github.com/shubk7/LibreTab.git
cd LibreTab
just check-tools
```

See [docs/DEVELOPMENT.md](docs/DEVELOPMENT.md). Run `just ci` before opening a pull request.

## Pull requests

External contributors: please use pull requests. (The maintainer works directly on `main`; see ADR-0017.)

- One concern per PR, small where possible.
- Conventional Commits for commit messages (`feat:`, `fix:`, `docs:`, `test:`, `refactor:`, `chore:`).
- Add tests. Bug fixes need a regression test.
- Update the docs if behavior, protocol or setup changes.
- Keep to the code rules in AGENTS.md and DEVELOPMENT.md: `unsafe` isolated and commented, no secrets in logs, no unbounded queues on the hot path.
- Don't add telemetry, analytics, ads or third-party network calls.
- New dependencies must have a GPLv3-compatible license (`cargo deny` checks this).

## Licensing and sign-off

By contributing you agree your work is licensed under GPL-3.0-only. We use the [Developer Certificate of Origin](https://developercertificate.org/): sign your commits with `git commit -s`.

## AI-assisted contributions

AI tools are welcome, with these rules:

- You are responsible for every line you submit. Read it, understand it, and be able to explain it.
- Say so in the PR description if a substantial part was AI-generated.
- Extra scrutiny applies to protocol, crypto, key handling, `unsafe`/FFI and driver code. Those PRs need a human reviewer who has read the code carefully.
- Don't submit generated code you haven't built and tested.

## Code of conduct

Be respectful and constructive. Harassment and personal attacks are not tolerated. Maintainers may remove comments, close issues and block people who violate this. (A formal Code of Conduct file can be added before the first release.)

## Reporting bugs

Include: OS and version, desktop environment/compositor, GPU(s) and driver, tablet model and Android version, transport used, LibreTab version, steps to reproduce, and logs (with any keys or pairing codes removed).
