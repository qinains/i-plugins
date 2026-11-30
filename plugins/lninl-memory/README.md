# LNINL Memory for `i`

A native Rust NDJSON worker and a browser WASM plugin share the same Rust logic
and tool schemas. Neither needs the LNINL app or Hub running.
Use LNINL's backup/export action to obtain a version `1.0.0` JSON backup, then
select only the records you want the agent to see. No LNINL database, credentials,
raw documents, device records, or correction context are bundled or accessed by
the worker.

## Native CLI

Run from the `i-plugins` repository root. Replace the example input path and IDs
with records you have reviewed in your own backup. Use a dedicated private
directory for the derived snapshot and manifest:

```sh
cargo build --locked --release --manifest-path plugins/lninl-memory/Cargo.toml
worker="$PWD/plugins/lninl-memory/target/release/lninl-memory"
umask 077
private_dir=$(mktemp -d)
"$worker" export /path/to/lninl-backup.json "$private_dir/ledger.json" \
  --claim CLAIM_ID --suggestion SUGGESTION_ID
"$worker" manifest "$private_dir/ledger.json" > "$private_dir/plugins.json"
i --plugins "$private_dir/plugins.json" -C /path/to/workspace \
  'Search my LNINL memory for Rust and cite the claim ID and source.'
```

You may also use `i --runtime console --plugins "$private_dir/plugins.json"`
for an interactive session. `--plugins` selects a manifest; it does not append
to an existing manifest. To retain other native plugins or custom providers,
append the generated tool entries to your existing trusted manifest's `tools`
array and preserve its other fields. The generator uses absolute paths; run it
again if either the binary or the ledger moves.

- `lninl_search_memory`: searches selected confirmed claims and returns claim ID,
  timestamp and available provenance. Matching is local and case-insensitive,
  not embeddings. Direct literal matches rank ahead of alias-only matches.
  A selected alias matches the entire query after whitespace normalization and
  expands once to a literal target phrase. These hits include `matched_alias`.
- `lninl_get_approval`: looks up an explicitly exported suggestion's recorded
  status and decision timestamp. No result is not evidence of approval.
- `lninl_draft_correction`: returns a draft against an existing claim. It does not
  save or submit it. Review and enter the correction in LNINL, then approve or
  reject it there. Reload a refreshed snapshot in a new `i` process to see the
  new decision.
- `lninl_draft_eval_case`: drafts a regression case with literal phrases that
  must or must not appear. It links the case to the selected claim's revision,
  but does not save the case.
- `lninl_check_eval_case`: checks supplied output against a reviewed case in the
  snapshot and reports missing and forbidden phrases without echoing the answer.

The exporter requires explicit `--claim` or `--suggestion` selection; flags may
be repeated. It will not overwrite an output file. Selected confirmed claims
include their text and source IDs when available, not raw source contents or
links. Selected decisions include IDs, status and timestamp, not proposal text.
Pending suggestions cannot be exported as decisions. The worker reads only the
snapshot path selected at launch, once per process. Tool arguments cannot choose
a file, mutate memory, approve a draft, or invoke the network. This is a native
worker under the OS user, not a sandbox. If you invoke it through a remote model,
the host can include returned content in model context. Review the exported text
before loading it. This is a local snapshot, not a signature or a live audit of
the original LNINL database.

To enable retrieval aliases, add `--alias ALIAS_ID` for each reviewed rule from
`retrieval_aliases` when exporting, alongside at least one `--claim`. Only
`active` aliases are accepted. The snapshot includes their IDs, names and target
phrases, not their suggestion or event details. Aliases never add claims to the
snapshot or search outside it. Review their text before uploading the snapshot.

## Review and run a regression case

Ask `i` to draft a case for a correction. Inspect the `case` object in the tool
result, edit the prompt and assertions as needed, then save only that object
to `case.json`. For the shape, see [the synthetic case](tests/fixture-case.json).
The regular LNINL backup does not export evaluation cases, so this step is
explicit. Once you approve the case locally:

```sh
"$worker" review-add "$private_dir/ledger.json" case.json "$private_dir/reviewed.json"
"$worker" eval "$private_dir/reviewed.json" CASE_ID answer.txt
"$worker" eval-batch "$private_dir/reviewed.json" answers.json
```

`review-add` writes a new snapshot and never overwrites either file. A case whose
claim revision changed must be reviewed again. To expose reviewed cases to `i`,
generate the native manifest from `reviewed.json`, or upload a copy as
`lninl-memory.json` for the browser. The plugin never approves or persists a
case on its own.

The checker uses case-insensitive literal phrases with collapsed whitespace.
This is not a semantic evaluation. It does not call a model or execute a test
prompt; run any model separately and provide its output. The batch input is an
array such as `[{"case_id":"rust-stack","text":"Rust and SQLite"}]`. Every
reviewed case needs one answer. A check returns exit code `0` on pass, `2` for a
failed check or missing answer, and `1` for invalid input or an I/O error.

## Browser workspace

The native worker is the exporter in both versions. Export the reviewed selection
to `lninl-memory.json` (instead of `ledger.json`) so the browser can find it.
Never upload the full backup. To rebuild the 0.3.0 browser package, use the tag's
source, Rust 1.100.0, and a trusted checkout of `qinains/i` at
`71b3db2c3195870ba9ecc3fad2dd2d4c75532e8d`. Run from the `i-plugins` root:

```sh
rustup toolchain install 1.100.0 --profile minimal --target wasm32-unknown-unknown
RUSTUP_TOOLCHAIN=1.100.0 sh plugins/lninl-memory/package-wasm.sh "$HOME/repos/i.lninl.com" \
  dist/lninl.memory-0.3.0.hplugin.zip
```

In the browser workbench, upload `lninl-memory.json` to the root of the workspace
where you want to use it. In **Settings → Plugins**, import the ZIP, inspect it,
install, then enable it for that workspace. The browser manifest grants read-only
workspace access, with no private storage or network. The guest only requests a
read of the fixed file name; tool arguments cannot change the file or workspace.
Refresh the snapshot by uploading a new export under the same name. New plugin
calls read the new file; the native worker needs a new process to reload it.

## Test

```sh
cargo test --locked --manifest-path plugins/lninl-memory/Cargo.toml
cargo test --locked --manifest-path plugins/lninl-memory/wasm/Cargo.toml
cargo build --locked --manifest-path plugins/lninl-memory/Cargo.toml
node plugins/lninl-memory/tests/smoke-i.mjs "$(command -v i)" \
  plugins/lninl-memory/target/debug/lninl-memory
# Requires the i browser workbench already built and Playwright Chromium installed:
node plugins/lninl-memory/tests/smoke-browser.mjs "$HOME/repos/i.lninl.com" \
  plugins/lninl-memory/target/debug/lninl-memory dist/lninl.memory-0.3.0.hplugin.zip
```

The fixtures contain synthetic data only, including values that must not appear
in the selected export. The smoke test calls a loopback model fixture through
the real `i` executable; no model account is needed. The browser smoke test also
uses a mocked model. The native worker is never a `.hplugin.zip`. The browser ZIP
can be imported locally without a catalog entry; publishing it requires a public
immutable release asset and a separate catalog submission.
