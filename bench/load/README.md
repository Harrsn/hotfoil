# The 24-hour load test

This is the exit test of Phase 4 in [ROADMAP.md](../../ROADMAP.md). It needs a machine that nothing else uses for a day.

## The machine

- Linux on x86-64 or ARM64, with 2 cores or more, 2 GB of memory and 5 GB of disk. A virtual machine is fine, but not WSL or a laptop, because they go to sleep.
- Not a server that does anything else. The test uses every core for the whole time.
- It talks only to itself, on ports 5080 and 5443, so it needs no domain and no open port.
- Rust, a C compiler, Python 3, Git and `openssl`. On Debian and Ubuntu: `sudo apt-get install -y build-essential git python3 openssl tmux`, and [rustup](https://rustup.rs).

## The steps

```sh
git clone https://github.com/Harrsn/hotfoil
cd hotfoil
git log -1 --format=%H                    # goes into the result
cargo build --release --locked
cargo install oha@1.17.0 --locked --no-default-features --features rustls
bench/load/run.py --hotfoil target/release/hotfoil --minutes 3
```

The last line is a trial. If it ends with `passed`, start the real one so that it goes on after you log out:

```sh
tmux new -s load
bench/load/run.py --hotfoil target/release/hotfoil --minutes 1440 2>&1 | tee load.txt
```

Leave with Ctrl+B and then D, and come back with `tmux attach -t load`. Each line is one round of 20 seconds, with the requests per second, the response times, the memory and the open files of the server.

## What counts as a pass

The last line says `passed`. The script checks all of this:

- It ran for 24 hours, and not one request failed or got a status other than 200. The sites are loaded again in the middle of every round, so more than 4,000 times.
- The highest memory in the last third is at most 10% and 2 MB above that in the first third. The first quarter of the time does not count, because buffers fill up in it.
- The open files did not grow by more than the 50 connections of the test.
- The server ended by itself when it was told to, with the status 0.

Anything else is a failure, also if it looks harmless. Keep `load.txt` in either case. If the machine restarted or ran out of memory because of something else, the run does not count and starts over.

After a pass, put the date, the machine and the last line of `load.txt` into [bench/README.md](../README.md), and tick the test off in the roadmap. It does not cover HTTP/3, for which there is no load generator in it.
