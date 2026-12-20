# Pristine Benchmark Tool

Standalone stdlib Python benchmark harness comparing `before` and `after` `pristine` binaries across named snapshot directories.

## Modes & Methodology

- Modes: `no-cache` disables caching. `cold` populates an empty results cache, `warm` reuses it and `incremental` changes one source file after populating it. `only-str1`, `jobs-1`, `jobs-2` and `jobs-4` disable caching. All modes leave the OS page cache intact.
- **Interleaved execution**: After an untimed warmup for both binaries, measured repeats alternate execution order (`before`/`after`, then `after`/`before`) to reduce thermal and OS page-cache bias.
- **Isolation & read-only inputs**: Every run uses an ephemeral `PRISTINE_CACHE_DIR`. `incremental` copies the snapshot once into a temporary directory, edits one non-hidden regular source file there, verifies warmup parity, verifies actual cache file creation and post-edit cache rewrite, and never modifies the input snapshot.
- **Process-group timeout**: Children spawn in their own session/process group (`setsid=True`) and are reaped via a bounded `os.wait4(pid, os.WNOHANG)` loop; timeouts kill the entire process group with `SIGKILL` and reap synchronously without PID-reuse races.
- **Metrics**: Median wall elapsed time and median `os.wait4` `ru_maxrss` (MiB). Note: `wait4` `ru_maxrss` reports peak RSS of the waited process (single-process max on POSIX), **not** summed aggregate memory across concurrent worker processes.
- **Strict parity**: Fails on zero checked files, unexpected exit codes, invalid JSON, unmatched `--workloads`, repeat drift, or any before/after exit-code, JSON, or verification-count delta. Exit 3 is accepted only for incomplete verification. Inspect `status` and `counts` in the results: matching reports can include the same unchecked files.

## Usage

To compare the two execution modes of a single release, supply the same binary twice. `threads` and `threads-str1` use isolated workers for `--before` and `--in-process` for `--after`, with caching disabled. `selected-str1` compares two versions with empty caches and `--only STR-1`. Each process worker has its own address space, so the RSS column alone cannot establish which mode uses less memory overall.

```sh
python3 -m benchmarks --before target/release/pristine --after target/release/pristine \
  --workload rust=/path/to/snapshot --modes threads threads-str1 --repeats 5
```

Run from the repository root with the development Python. Use source snapshots with the same Git metadata and relative paths for both builds. For example, `{"workloads": [{"name": "python"}, {"name": "tsx"}]}` selects the `python/` and `tsx/` subdirectories of `--corpora-dir`. A workload can also specify a `path` inside that directory.

```bash
python3 -m benchmarks \
  --before /path/to/before \
  --after target/release/pristine \
  --config /path/to/workloads.json \
  --corpora-dir /path/to/corpora \
  --repeats 3 \
  --json-out /path/to/results.json
```

Or pass named snapshot directories directly:

```bash
python3 -m benchmarks \
  --before /path/to/before \
  --after target/release/pristine \
  --workload python=/path/to/corpora/python \
  --workload rust=/path/to/corpora/rust \
  --modes no-cache warm incremental \
  --repeats 3
```
