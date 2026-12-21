# Design review

## 1. How does a scan handle duplicate keys?

The heap sorts by smallest key, then newest generation. Only the first copy of a key survives, and a tombstone hides every older copy.

## 2. Why sync the directory?

A file sync protects its bytes. The parent directory must also persist the name before a manifest can refer to it.

## 3. Why keep deleted keys?

An older run can still contain the value. Dropping its tombstone too early would bring the key back.

## 4. Why limit records?

Recovery allocates buffers based on stored sizes. The one MiB bound limits an individual WAL record and a separate size trigger flushes repeated updates.

## 5. What would you profile first?

Compare the block miss counter against file reads. Then separate sync time from JSON serialization to explain p99 spikes.

## Suggested commit order

1. Encode checksummed WAL records
2. Publish immutable tables through a manifest
3. Add Bloom filters and block caching
4. Merge ranges and compact adjacent tables
5. Test crashes and compare durable updates
