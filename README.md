# Reviews

Rust WASM migration of [LNbits Paid Reviews](https://github.com/lnbits/paidreviews/tree/bcaed877e4f720658df241aa7bc880ddbc21ddb5).
The original license and tile artwork are retained. For isolated FakeWallet
evaluation only. Existing Python databases are outside the scope of this build.

## Collect and moderate feedback

Create a listing with a Lightning wallet, comma-separated tags and a price
in sats. Use zero for free reviews. The character limit follows the original
Python validation, with up to 3,000 characters per review. Use **Sync registry
tags** to merge the LNbits extension catalog with your custom tags. The only
approved HTTP origin is `https://raw.githubusercontent.com`.

Share the QR or a tag link. Reviewers choose a category, enter a rating from
0 to 1,000 and add an optional name and comment. A review becomes public
when its invoice settles or immediately if free. **Activity** supports
search, sorting, pagination and removal. Removing a review clears its
content and updates the totals in the same transaction. Retiring a tag
stops new submissions to it while existing reviews remain in the overall
feed until removed.

Each paid review sends 2% of its price, rounded down to whole sats, to
`lnbits@nostr.com` from the receiving wallet. Use **Wallet permissions**
to authorize this. Payment failure stays visible separately from review
publication. Tests simulate the remote catalog and developer address. Live
network delivery and production traffic have not been verified.

## Recovery

Settlement requires a matching owner, source, wallet, payment hash and amount.
The customer can reopen the private receipt to check the stored invoice status.
Use **Refresh invoice** to reconcile with the funding source. An order still
marked `issuing` needs manual investigation if the host did not return an
invoice reference. Never issue another payment based only on a timeout.

The extension fetches the developer invoice first, verifies its amount,
and reserves the hash before paying. A lookup failure spends nothing. The
operator can explicitly retry it or a confirmed failure. Check a reserved
tribute against the wallet. A missing or inconsistent result stays reserved.

When a payment reply is lost, only the operator can reconcile it. The
extension checks up to 1,000 tagged outgoing payments from the sending
wallet in the five minutes after the attempt began. A successful debit
must match the invoice hash, exact amount and unique wallet memo for
that attempt. A failed or missing match leaves the reservation in place
for manual investigation. No transfer is retried automatically.

Grant only the needed maximum per payment and enable external destinations
for the developer address. These limits apply per payment, not per day.

## Build and verification

Use Rust 1.96.1, Node.js 24 and Python 3.12. Point `LNBITS_CORE_PATH` at a
clean [LNbits dev checkout](https://github.com/lnbits/lnbits/commit/19b80723d1bc3a4207b03efc76819c7825fedb83)
with no instance configuration. Run the following in the extension checkout.

```sh
export LNBITS_CORE_PATH=/absolute/path/to/lnbits
(cd "$LNBITS_CORE_PATH" && uv sync --locked && npm ci --ignore-scripts && npx playwright install chromium)
rustup target add wasm32-wasip2
rustup component add clippy rustfmt
make check
make test-integration PYTHON="$LNBITS_CORE_PATH/.venv/bin/python"
(cd dist && shasum -a 256 -c SHA256SUMS)
```

The CI verify job builds the component from Rust, packages an installer ZIP,
checks the manifest, exercises the WIT imports and exports on a temporary
FakeWallet server, and runs activation and reactivation tests. Chromium
covers management and customer pages at 1440 and 390 pixels. Set
`SCREENSHOTS=1` for screenshots under `dist`. No provider credentials are
needed. The harness and bridge adapt code from LNbits offlinepos and
twentyone. See `LICENSE.offlinepos` and `LICENSE.twentyone`.
