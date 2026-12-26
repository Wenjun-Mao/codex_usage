# 0077: Sound receipts and output estimates

Accepted for 3.1.3, 2026-12-24.

## Evidence

[Sound in Codex](https://help.openai.com/en/articles/20001764-generating-sound-in-chatgpt-and-codex)
does not have a public API price. Local completion records can prove a
successful request and a WAV result without giving a token count, bill,
decoded duration or balance change.

Recognize a typed Sound MCP completion, never assistant text, a filename,
a download, a history listing or the size of an audio file. Match the
owning thread and turn. A successful generation or extension needs a
unique Sound receipt and a nonempty WAV reference. A matching retrieval
can complete a pending submission, but is not itself a generation. Resolve
duplicate calls and receipts over trusted generations before filtering by
original project and day. Contradictions must not create extra spend.

Keep only the generation and project links, domain-separated digests,
timing, request duration, outcome, operation, WAV byte count and eligibility
for comparison. Do not dereference links. The optional table is additive
to schema 7; readers of old ledgers cannot infer zero audio usage. Fleet
views mixing old and new writers cannot claim complete coverage.

## Estimation

Report `sound-realtime-output-v1` separately, at read time. For each
eligible clip use the requested new audio in 100 ms increments. Extensions
require an unambiguous continuation source. Never infer seconds from WAV
size, elapsed tool time, the total mixed track or a quota delta. Suppress
the estimate when duration is unavailable, evidence conflicts, or a usage
receipt is present (including partial and zero).

- [Realtime assistant audio](https://developers.openai.com/api/docs/guides/voice-latency-cost?voice-api=realtime)
  uses approximately one output token per 50 ms: 20 per second.
- [GPT-Realtime-2.1](https://developers.openai.com/api/docs/models/gpt-realtime-2.1)
  lists $64 per million audio output tokens, or $0.00128 per second.
- Use 25 Standard credit-equivalents per API-equivalent dollar, as in
  [ImageGen's unmetered output comparison](0043-image-generation-accounting.md#unmetered-outputs-in-312):
  0.032 per second. This is an analogy, not a currency conversion or a
  published Sound rate.

For 2.4 requested seconds the comparison gives 48 output tokens, $0.003072
and 0.0768 credit-equivalents. This excludes prompts, context, tools and
per-request overhead. It must not change language totals, CSV activity,
project economics, measured usage, allowance readings or forecasts.

## Recovery

New captures publish audio with the source generation. The one-time upgrade
uses a bounded reverse scan of retained recent plaintext prefixes, with
source guards and a unique trusted project match for the same owner and
turn. Progress survives restart. Historical coverage is not guaranteed;
unavailable, ambiguous or skipped history is not a zero-cost observation.
Image recovery is independent: verified compressed history can restore
completion evidence, but a saved PNG can only nominate an owner for review.

### Scheduled recovery in 3.1.4

Keep the foreground byte limit. A successful scheduled-mode capture may
also grant idle work to the same collector, home and ledger. Resume the
committed reverse cursor in 8 to 64 MiB passes, adapting the budget and
pause to elapsed time. Recheck capture priority between blocks of at most
8 MiB. A pass neither runs an account probe nor records a new capture.
Manual Only and one-shot runs do not schedule idle work.

The cursor counts session-log bytes, not audio bytes. Modification time
selects candidate files; an individual row timestamp is not a safe stop
point in an out-of-order log. Skip decoding a block only when it cannot
contain a receipt and no turn opener is outstanding. Check both fragments
of a split boundary and recheck any 3.1.3 deferred matches lacking that
proof. Reconfirm the unique project when resolving a deferred turn.
Do not persist the raw turn ID or a fragment of the source.

An older schema-7 writer can leave a trusted checkpoint without a native
inventory receipt. In foreground capture only, recover a single unchanged
plaintext log when both 64 KiB guards together cover all bytes, the owner
is unambiguous, and the original language and ledger rows agree. Decode
the checked bytes directly. Revisit these boundaries once on upgrade from
3.1.3 without resetting existing cursors or clearing other partial coverage.
Never mint a language receipt from this check or assume that the unguarded
middle of a longer file is unchanged.

An interrupted pass rolls back together with its cursor. A changing source
cannot consume another source's grant or publish an unchecked receipt.
Only a verified foreground rotation can transfer pending prefix recovery.
Publishing audio yields to an active report; moving the cursor alone does
not invalidate the displayed ledger revision.
