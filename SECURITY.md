# Security policy

## Supported versions

Security fixes go into the latest release. Older versions are not patched; update to the latest
release from the [download page](https://gis.solvor.co.in/download/).

| Version | Supported |
| --- | --- |
| 0.1.x | Yes |

## Reporting a vulnerability

Please **do not open a public issue** for a security problem.

- Use GitHub's private vulnerability reporting: the **Security** tab of this repository, then
  **Report a vulnerability**; or
- email **contactus.solvor@gmail.com** with "Security" in the subject.

Include what you found, the affected version and component (desktop app, web app or API,
installer, region or tool packs, update channel), steps to reproduce, and the impact you expect.

We aim to acknowledge reports within 3 working days and to agree a fix and disclosure date with
you. We credit reporters in the release notes unless you prefer otherwise.

## Scope

In scope:

- the desktop app and its installer, updater and pack installation (signature checks on data
  sets, `.sgispack` region packs, `.sgistool` tool packs and app updates);
- the hosted web app and API (accounts, sessions, project access, published maps, uploads, quotas);
- the build and release scripts in this repository.

Out of scope: the third-party public services the app calls (for example OpenStreetMap, WorldPop
or STAC catalogues); report those to their operators. Self-hosted deployments are the
responsibility of whoever runs them, but problems in our deployment guide are in scope.

## Signing keys

Release artifacts, data sets, region packs, tool packs and updates are signed. The public keys
are built into the app; the private keys are never stored in this repository. If you believe a
signing key has been exposed, report it as above.
