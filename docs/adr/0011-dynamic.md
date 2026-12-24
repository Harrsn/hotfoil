# 0011: Forms and functions

**Status:** accepted, December 2026

Most sites need one or two things that files cannot do, such as a contact form. That should not take a second server. It should also not cost anything on sites that have neither, so both are Cargo features that are off by default. The server knows them only as a function from request to response, and looks for them only on a site that has some.

## Forms

What visitors send goes into SQLite, as one row with the fields as JSON. There is no table for each form, because then changing a form would mean changing a database.

- The `Origin` header has to be that of the site, so other sites cannot send forms in the name of their visitors.
- A field that people do not see catches simple bots, and 20 forms an hour from one address are the limit.
- No files, and no email. Sending email reliably is a service of its own. `hotfoil submissions` prints everything as JSON for whatever comes next.

## How a function sees a request

**A. CGI.** The request is in the environment and standard input, and the response goes to standard output. Any language that compiles to `wasm32-wasip1` can do it without a library.
**B. The WASI HTTP interface.** The coming standard, with streaming. It needs a toolchain for components, which few languages have.
**C. An interface of our own.** Would need a library for every language.

A. It is from 1997 and still the smallest thing that works. B can be added next to it.

## Limits

Each request gets a new instance with no files, no network, and no environment but the request and what the configuration names. By default it has one second and 64 MB, and 64 run at the same time. `wasmtime` enforces this, in a version with long-term support, because a sandbox has to get its security fixes.

Functions therefore cannot call other services yet. That should come as an explicit list of hosts in the configuration.
