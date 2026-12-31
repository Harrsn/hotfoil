# Checking HTTP/3 in browsers

`run.py` checks HTTP/3 with quic-go and with Chrome in CI, but there Chrome has to be told to use it. On its own, a browser switches only for a real domain with a certificate that it trusts. This is the check for that. It is the exit test of Phase 6 in [ROADMAP.md](../../ROADMAP.md), and takes about half an hour.

## What it needs

- A new virtual machine with a public address, at any provider. The smallest is enough, with Debian or Ubuntu on x86-64. **Do not use a machine that does anything else**, above all not one that serves hotfoil.dev: this takes ports 80 and 443 for itself, and step 5 changes the firewall.
- A name for it, such as `h3.example.com`, with an `A` record to that address. At Cloudflare, set it to "DNS only". Otherwise the browser talks to Cloudflare, and the check says nothing about HotFoil.
- TCP ports 22, 80 and 443 and **UDP port 443** open, in the provider's firewall as well.
- Chrome, Firefox and Safari in a current version. An iPhone will do for Safari.

## The steps

1. Log in to the machine as root, and put the name and your email address into variables. Let's Encrypt gets the address.

   ```sh
   name=h3.example.com
   email=you@example.com
   ```

2. Get the released binary, check it, and get the test site of the same version:

   ```sh
   version=v0.1.0-alpha.1
   file=hotfoil-x86_64-unknown-linux-musl
   curl -fLO "https://github.com/Harrsn/hotfoil/releases/download/$version/$file.tar.gz"
   curl -fLO "https://github.com/Harrsn/hotfoil/releases/download/$version/SHA256SUMS"
   sha256sum --check --ignore-missing SHA256SUMS
   tar xzf "$file.tar.gz"
   install "$file/hotfoil" /usr/local/bin/
   mkdir source
   curl -fL "https://github.com/Harrsn/hotfoil/archive/refs/tags/$version.tar.gz" | tar xz -C source --strip-components=1
   ```

3. Start the server:

   ```sh
   cd source/tests/http3/browser
   sed -i "s/h3.example.com/$name/; s/you@example.com/$email/" server.toml
   hotfoil build .
   hotfoil serve --config server.toml | tee log.txt
   ```

   Within a minute it says `certificate for h3.example.com is valid until …`, with your name.

4. In each browser, open `https://h3.example.com/check.html`. The first time it says `h2`. Reload it up to five times, a few seconds apart, until it says "Everything used HTTP/3". Firefox and Safari can take longer than Chrome.

   A browser that does not tell which version it used can still pass. Look for its requests in the log, in a second shell: `grep '"http":"3"' ~/source/tests/http3/browser/log.txt`.

5. In the second shell, block UDP, as many company networks do:

   ```sh
   iptables -I INPUT -p udp --dport 443 -j DROP
   ip6tables -I INPUT -p udp --dport 443 -j DROP
   ```

   Reload the page in the tab that is still open. Then quit the browser completely, start it and open the page again. Both have to show the page, now over `h2`. Undo it with `iptables -D INPUT 1` and `ip6tables -D INPUT 1`.

6. Delete the machine and the DNS record.

## What counts as a pass

- In step 4, all three browsers get the page and the 20 requests over `h3`, without any setting changed.
- In step 5, all three show the page within 10 seconds, without an error.
- `log.txt` has no line with `"level":"error"`, and no status of 500 or above.

Write down the versions of the browsers and the date. If something fails, keep `log.txt`, and note the browser, the step and what it showed. This shares a line in `ROADMAP.md` with the [24-hour load test](../../bench/load/README.md), which has passed, so that line can be ticked once this has too.
