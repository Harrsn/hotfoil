# 0008: The production server

**Status:** accepted, December 2026

## TLS library

**A. `rustls` with `aws-lc-rs`.** The default of `rustls`. Includes the post-quantum key exchange that current browsers use. Needs a C compiler to build, and adds about 2 MB.
**B. `rustls` with `ring`.** Smaller. `rustls` now marks it as deprecated, because it has no post-quantum algorithms.
**C. OpenSSL.** Would have to be linked statically and followed closely for security updates.

A. This is the one part of HotFoil that is not Rust throughout. Writing or choosing less used cryptography to avoid that would be a bad trade.

## Certificates

`instant-acme` speaks the protocol. Certificates come through the HTTP challenge, which needs port 80 and nothing else. The DNS challenge would allow wildcards and servers that are not public, at the price of an integration for every DNS provider. It can be added later. Until then, such certificates can be loaded from files.

Renewal is due after two thirds of the lifetime. That works for 90 days as well as for shorter ones. After a failure the pause doubles, from one minute to twelve hours, because authorities limit failures.

The operator has to write `accept_terms = true`. HotFoil does not agree to anyone's terms on its own.

## What happens to a request

- Every address is a key in a table that is built when a site is loaded. Files up to 1 MB are in memory. Larger ones are read from disk, and only if they are still what was loaded.
- An address has one form. `/about/` redirects to `/about`, and the other names of a site and plain HTTP redirect to the main name over HTTPS in one step.
- The default headers are those that cannot break a page: `nosniff`, a referrer policy, HSTS over HTTPS, and a content security policy that limits framing, `<base>` and plugins. Limiting scripts is up to the site, because only it knows which it uses.
- Queries are not logged, because they can hold secrets.

## One timeout

A connection is closed when nothing was read or written for 75 seconds. That covers clients that vanish, never finish a request, or never read the response, in every version of HTTP, without a separate rule for each. Headers have to arrive within 10 seconds.

## Changing sites

SIGHUP loads the configuration and every site again, and swaps them in at once. If anything is wrong, the old ones stay. Listening addresses need a restart.
