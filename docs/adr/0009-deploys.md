# 0009: Deploys

**Status:** accepted, December 2026

Follows [ADR 0003](0003-content-addressed-releases.md), which chose content-addressed releases.

## How deploys reach the server

**A. HTTPS requests to the site itself, signed with Ed25519.** One port, one certificate, and no account on the server.
**B. SSH.** No new code that faces the network, and people have keys already. But everyone who deploys needs an account that can run a command, and Windows servers rarely have one.
**C. A separate port.** Can be closed with a firewall, but needs a certificate and an opening of its own.

A. To limit what strangers can reach, the signature is checked before anything of the body is read. It covers the method, host, path, time, a number used once, and the hash of the body. The server refuses deploys over plain HTTP, except from the same machine.

## Previews

**A. A cookie.** The address of a preview holds a random token and sets a cookie. That browser then sees the preview at the usual addresses.
**B. A subdomain for each.** Nicer to share, but needs a wildcard in the DNS and a certificate for every preview.
**C. A path such as `/preview/abc/about`.** Links such as `/about` would lead back to the live site.

A. It works everywhere without setup. The token is kept out of the log and the `Referer` header.

## What is kept

The last ten releases, all those of the last hour, the active one, and previews for two weeks. Files that none of them uses are removed after a deploy, but only when they have been there for a day, because they may belong to a deploy that is still uploading.

Files named by a hash are served from every release that is kept, so a page loaded just before a deploy still finds its images just after.

## What can go wrong

Files are written to `tmp/`, synced and renamed, and `current` is written last. Tests kill the process at random moments and check that the store is whole each time. Contents are hashed again when they are loaded, so a damaged disk leads to an error in the log and not to a damaged page.
