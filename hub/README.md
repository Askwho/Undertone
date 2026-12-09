# The Undertone hub

PCs in step with each other (see *More than one PC* in the main README) keep each other
up to date directly while they are on together. The hub is for when they aren't: each PC
leaves what changed there, and one that was off catches up from it, even if the others are
off by then.

It is a small [Cloudflare Worker](https://developers.cloudflare.com/workers/) with a
[Durable Object](https://developers.cloudflare.com/durable-objects/) for each group of
PCs. You deploy it to your own Cloudflare account; the free plan is far more than a few
PCs need.

## What it can see

Very little. Each record is sealed on your PCs (XChaCha20-Poly1305, with a key derived
from a secret only they hold) before it is sent, under a name that is a hash of what it is
about. The hub sees opaque names, sealed records, the order of changes and when they
arrived, and the address they came from. It keeps the newest record under each name and
hands back what arrived after a point a PC names.

A group is named by an id derived from the PCs' secret. The first token a group is shown
becomes the only one it accepts (it keeps a hash of it).

## Deploy

You need [Node.js](https://nodejs.org) and a Cloudflare account.

```sh
cd hub
npm install
npx wrangler login      # once: opens the browser to sign in to Cloudflare
npx wrangler deploy
```

Wrangler prints the hub's address, such as `https://undertone-hub.<you>.workers.dev`. In
Undertone, open *Settings*, go to *Your other PCs*, and enter it under **Hub** on any one
of the PCs; the others pick it up.

To run it on your own domain instead, add a
[custom domain](https://developers.cloudflare.com/workers/configuration/routing/custom-domains/)
to the Worker in the Cloudflare dashboard and use that address.

## Test

```sh
npx wrangler dev        # in one terminal: the hub on http://127.0.0.1:8787
npm test                # in another
```

`HUB=https://your-hub.example npm test` runs the same checks against a deployed hub (it
makes a throwaway group and deletes it again).

## The interface

| | |
|---|---|
| `GET /v1/hello` | `{"undertone": "hub", "version": 1}` |
| `POST /v1/{group}/push` | body `{"records": [{"k", "h", "b"}]}`: name (32 hex), stamp, sealed record (base64). Returns `{"taken", "seq"}` |
| `GET /v1/{group}/pull?since=N&limit=M` | `{"records", "next", "more", "epoch"}`; a new `epoch` means the group started again |
| `DELETE /v1/{group}` | forgets the group and everything in it |

Every call but `hello` needs `Authorization: Bearer <token>`.
