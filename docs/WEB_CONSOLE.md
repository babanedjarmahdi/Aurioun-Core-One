# Web console

A single page served by the Core itself. It is compiled into `aurioun.exe` from
`core/web/index.html`, so there is nothing to install.

```bash
target/release/aurioun.exe serve
```

Then open **http://127.0.0.1:7311/**.

## Pages

| Page | What it does |
| --- | --- |
| Requests | Send a listing, a calculation or a note, with one or more attached files (text or binary; up to 12 in the console). Shows the status, each field with every Expert's value (conflicts highlighted, never resolved), each Expert's version and latency, and the full JSON |
| Experts | Installed components: switch version, roll back, remove an inactive version, enable / disable, load / stop; install a new version from a folder |
| Memory | Add a note, search notes |
| System status | Core and whole-tree memory, budget, evictions, each running Expert, CPU features; one-click health check of every Expert; refreshes every 5 s |

## Design

TerraFlow CRM's "Ink & Brass" language (tokens copied from
`TerraFlow-CRM/apps/web/src/tokens.css`):

- warm paper neutrals and ink text; midnight-navy accent for actions; brass only for the
  active page and the brand mark; state colours only for state;
- IBM Plex Sans Arabic type scale (12 / 13 / 14 / 16 / 20 / 24) and four radii;
- Arabic and right-to-left by default, English switch in the top bar;
- light and dark themes;
- tables rather than cards, one outline icon family, no emoji;
- the Aurioun wordmark from `TerraFlow-CRM/aurioun_logo.svg`, with the star in brass.

The language and theme choices are remembered in the browser.

## Constraints

- **Offline.** The page fetches no web fonts or scripts. IBM Plex Sans Arabic is used
  when installed, otherwise Segoe UI / Tahoma.
- **Text-only rendering.** All data is inserted as text, never as HTML.
- **Security.** The API has no authentication, so a browser page creates a cross-site
  risk. The server therefore:
  - accepts only `Host: 127.0.0.1 / localhost / [::1]` on its own port, which defeats
    DNS rebinding;
  - refuses any browser `Origin` other than its own;
  - requires `Content-Type: application/json` on POST, so no cross-site form or
    "simple" request can reach a mutating endpoint;
  - sends a strict Content-Security-Policy, `X-Frame-Options: DENY` and `nosniff`.

  Tested: the console's origin gets 200; a foreign origin or host gets 403.
