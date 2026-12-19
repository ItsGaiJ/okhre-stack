# Code signing policy

Free code signing provided by [SignPath.io](https://about.signpath.io), certificate by
[SignPath Foundation](https://signpath.org).

## What is signed

Each release's five programs (`okhre.exe`, `okhre-agent.exe`, `okhre-gui.exe`,
`okhre-helper.exe` and `okhre-shim.exe`) and its installer. They are built from this
repository's source by the release workflow on GitHub Actions
(`.github/workflows/release.yml`), from the commit the release's tag names. Nothing built
elsewhere is signed.

The tools Okhre downloads for you, such as PHP, nginx and MySQL, are not part of a release
and are not signed by this project. Okhre checks each against its publisher's SHA-256 or
signature before unpacking it.

## Team roles

- Committers and reviewers: [ItsGaiJ](https://github.com/ItsGaiJ)
- Approvers: [ItsGaiJ](https://github.com/ItsGaiJ)

Every change from someone who is not a committer, such as a pull request, is reviewed by a
committer before it is merged. Every signing request is approved by hand by an approver.
All team members use multi-factor authentication on GitHub and SignPath.

## Privacy

This program will not transfer any information to other networked systems unless
specifically requested by the user or the person installing or operating it. See
[PRIVACY.md](PRIVACY.md) for what Okhre asks, of whom, and when.
