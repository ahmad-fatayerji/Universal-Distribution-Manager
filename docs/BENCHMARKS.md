# Benchmarks

```sh
cargo run --release -p udm-bench                      # the matrix, 32 MiB per version, under a minute
cargo run --release -p udm-bench -- 1024 "asset"      # one scenario at 1 GiB
cargo run --release -p udm-bench -- limits [file]     # what the machine and the libraries can do at best
cargo run --release -p udm-bench -- scale 1000000 1   # planning and metadata for a million files
cargo run --release -p udm-bench -- files <dir> "asset" 1024
cargo run --release -p udm-bench -- single <dir> 5 [fast|balanced|maximum]
```

`files` writes a scenario to `<dir>/old` and `<dir>/new`. `single` runs one method (0 to 5, in the order of the matrix) on these or any other two folders, for real data and for watching the memory of the process.

Every row makes a real `.udmpatch`, rebuilds every file from the old folder plus the patch, and checks the hashes. The data is synthetic and deterministic; real installations differ. "Full zstd" compresses every differing file whole and counts no metadata; patch sizes are whole files, including the target manifest. "Create" includes the recipient's signing time for signature deltas, and excludes scanning. "Rebuild" hashes on one thread instead of writing, and is not how updates are applied.

## The matrix

Windows 11 desktop, 20 hardware threads, NVMe SSD, release build, Balanced effort, 32 MiB per version, while other programs were compiling. Sizes are reproducible; times vary by a factor of two and more between runs on a busy machine.

| scenario | method | patch MiB | of full % | create s | rebuild s | deltas |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| identical | full zstd | 0.000 | 100.0 | 0.00 | - | 0 |
| identical | chunks 16K | 0.056 | 0.0 | 0.12 | 0.01 | 0 |
| identical | chunks 64K | 0.014 | 0.0 | 0.09 | 0.01 | 0 |
| identical | chunks 256K | 0.004 | 0.0 | 0.03 | 0.05 | 0 |
| identical | chunks 1M | 0.001 | 0.0 | 0.02 | 0.01 | 0 |
| identical | signature delta | 0.014 | 0.0 | 0.07 | 0.01 | 0 |
| identical | prefix delta | 0.014 | 0.0 | 0.08 | 0.00 | 0 |
| insert/delete (40 edits) | full zstd | 22.808 | 100.0 | 0.58 | - | 0 |
| insert/delete (40 edits) | chunks 16K | 0.886 | 3.9 | 0.20 | 0.06 | 0 |
| insert/delete (40 edits) | chunks 64K | 2.556 | 11.2 | 0.11 | 0.05 | 0 |
| insert/delete (40 edits) | chunks 256K | 9.592 | 42.1 | 0.60 | 0.10 | 0 |
| insert/delete (40 edits) | chunks 1M | 17.455 | 76.5 | 0.22 | 0.13 | 0 |
| insert/delete (40 edits) | signature delta | 0.245 | 1.1 | 0.30 | 0.03 | 1 |
| insert/delete (40 edits) | prefix delta | 0.031 | 0.1 | 0.35 | 0.03 | 1 |
| scattered edits, 1 per 8 KiB | full zstd | 22.815 | 100.0 | 0.86 | - | 0 |
| scattered edits, 1 per 8 KiB | chunks 16K | 22.735 | 99.6 | 0.41 | 0.23 | 0 |
| scattered edits, 1 per 8 KiB | chunks 64K | 22.834 | 100.1 | 0.41 | 0.11 | 0 |
| scattered edits, 1 per 8 KiB | chunks 256K | 22.821 | 100.0 | 0.38 | 0.34 | 0 |
| scattered edits, 1 per 8 KiB | chunks 1M | 22.819 | 100.0 | 0.34 | 0.22 | 0 |
| scattered edits, 1 per 8 KiB | signature delta | 19.988 | 87.6 | 0.46 | 0.10 | 1 |
| scattered edits, 1 per 8 KiB | prefix delta | 0.027 | 0.1 | 0.45 | 0.05 | 1 |
| scattered edits, 1 per 512 KiB | full zstd | 22.803 | 100.0 | 0.42 | - | 0 |
| scattered edits, 1 per 512 KiB | chunks 16K | 1.034 | 4.5 | 0.11 | 0.05 | 0 |
| scattered edits, 1 per 512 KiB | chunks 64K | 4.219 | 18.5 | 0.10 | 0.05 | 0 |
| scattered edits, 1 per 512 KiB | chunks 256K | 14.182 | 62.2 | 0.11 | 0.08 | 0 |
| scattered edits, 1 per 512 KiB | chunks 1M | 22.488 | 98.6 | 0.18 | 0.12 | 0 |
| scattered edits, 1 per 512 KiB | signature delta | 0.337 | 1.5 | 0.12 | 0.03 | 1 |
| scattered edits, 1 per 512 KiB | prefix delta | 0.015 | 0.1 | 0.08 | 0.03 | 1 |
| compressed archive, 1/10 changed | full zstd | 32.000 | 100.0 | 0.06 | - | 0 |
| compressed archive, 1/10 changed | chunks 16K | 4.878 | 15.2 | 0.06 | 0.06 | 0 |
| compressed archive, 1/10 changed | chunks 64K | 9.585 | 30.0 | 0.06 | 0.06 | 0 |
| compressed archive, 1/10 changed | chunks 256K | 24.421 | 76.3 | 0.07 | 0.08 | 0 |
| compressed archive, 1/10 changed | chunks 1M | 31.461 | 98.3 | 0.08 | 0.09 | 0 |
| compressed archive, 1/10 changed | signature delta | 3.265 | 10.2 | 0.15 | 0.04 | 1 |
| compressed archive, 1/10 changed | prefix delta | 3.265 | 10.2 | 0.18 | 0.04 | 1 |
| asset package | full zstd | 23.055 | 100.0 | 0.69 | - | 0 |
| asset package | chunks 16K | 1.669 | 7.2 | 0.05 | 0.06 | 0 |
| asset package | chunks 64K | 2.290 | 9.9 | 0.06 | 0.05 | 0 |
| asset package | chunks 256K | 4.186 | 18.2 | 0.08 | 0.07 | 0 |
| asset package | chunks 1M | 10.593 | 45.9 | 0.10 | 0.08 | 0 |
| asset package | signature delta | 1.476 | 6.4 | 0.18 | 0.04 | 1 |
| asset package | prefix delta | 1.430 | 6.2 | 0.10 | 0.04 | 1 |
| renames and duplicates | full zstd | 30.404 | 100.0 | 0.14 | - | 0 |
| renames and duplicates | chunks 16K | 0.079 | 0.3 | 0.01 | 0.04 | 0 |
| renames and duplicates | chunks 64K | 0.117 | 0.4 | 0.01 | 0.04 | 0 |
| renames and duplicates | chunks 256K | 0.173 | 0.6 | 0.01 | 0.04 | 0 |
| renames and duplicates | chunks 1M | 1.584 | 5.2 | 0.03 | 0.05 | 0 |
| renames and duplicates | signature delta | 0.117 | 0.4 | 0.08 | 0.04 | 0 |
| renames and duplicates | prefix delta | 0.117 | 0.4 | 0.06 | 0.04 | 0 |
| many small files, 5% edited | full zstd | 1.179 | 100.0 | 0.01 | - | 0 |
| many small files, 5% edited | chunks 16K | 1.356 | 115.1 | 0.11 | 0.03 | 0 |
| many small files, 5% edited | chunks 64K | 1.328 | 112.7 | 0.10 | 0.02 | 0 |
| many small files, 5% edited | chunks 256K | 1.328 | 112.7 | 0.05 | 0.02 | 0 |
| many small files, 5% edited | chunks 1M | 1.328 | 112.7 | 0.05 | 0.02 | 0 |
| many small files, 5% edited | signature delta | 1.217 | 103.2 | 0.75 | 0.03 | 126 |
| many small files, 5% edited | prefix delta | 0.191 | 16.2 | 0.03 | 0.02 | 205 |
| all new content | full zstd | 22.805 | 100.0 | 0.25 | - | 0 |
| all new content | chunks 16K | 22.976 | 100.7 | 0.08 | 0.09 | 0 |
| all new content | chunks 64K | 22.824 | 100.1 | 0.08 | 0.10 | 0 |
| all new content | chunks 256K | 22.811 | 100.0 | 0.09 | 0.11 | 0 |
| all new content | chunks 1M | 22.809 | 100.0 | 0.10 | 0.12 | 0 |
| all new content | signature delta | 22.824 | 100.1 | 0.32 | 0.11 | 0 |
| all new content | prefix delta | 22.824 | 100.1 | 0.19 | 0.09 | 0 |

## One gibibyte, and real programs

Same machine, `single`, Balanced effort, before and after the delta and packing code was reworked. The best time of three or more alternating runs, and the largest working set of the whole process in any of them.

| data | method | patch MiB | create s | peak MiB |
| --- | --- | --- | --- | --- |
| asset package, 1 GiB | chunks 64K | 53.7 → 55.4 | 0.23 → 0.11 | 180 → 106 |
| asset package, 1 GiB | signature delta | 42.0 → 41.4 | 1.7 → 0.69 | 184 → 157 |
| asset package, 1 GiB | prefix delta | 42.0 → 33.2 | 1.8 → 0.19 | 184 → 175 |
| insert/delete, 1 GiB | signature delta | 1.34 → 1.22 | 1.5 → 0.39 | 40 → 24 |
| insert/delete, 1 GiB | prefix delta | 1.34 → 0.47 | 1.5 → 0.06 | 40 → 18 |
| all new content, 1 GiB | chunks 64K | 709 → 731 | 2.8 → 1.5 | 265 → 144 |
| all new content, 1 GiB | signature delta | 709 → 731 | - | 659 → 215 |
| two builds of a 59 MiB and a 15 MiB program | prefix delta | 16.4 → 10.7 | 0.46 → 0.24 | 287 → 174 |
| the next build of the larger one | prefix delta | 12.9 → 7.0 | 0.81 → 0.20 | 253 → 155 |

The times of "all new content" are mostly those of the disk, and ranged from 2.8 to 5.1 s before and 1.5 to 2.6 s after. New content became 3 % larger because Balanced now means Zstandard level 3 instead of 5, which compresses two to three times as fast.

Effort on the same programs, all with the old folder at hand:

| effort | first pair, MiB | create s | peak MiB | second pair, MiB | create s | peak MiB |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Fast | 12.7 | 0.20 | 159 | 7.5 | 0.17 | 138 |
| Balanced | 10.7 | 0.21 | 176 | 7.0 | 0.18 | 150 |
| Maximum | 7.7 | 12.8 | 394 | 5.2 | 2.1 | 365 |

## A million files, eight million chunks

`scale`, seconds, best of three, before and after:

| step | 1 000 000 files of 1 chunk | 8000 files of 1000 chunks |
| --- | --- | --- |
| plan | 0.89 → 0.47 | 0.77 → 0.15 |
| create a patch without content | 7.7 → 3.9 | 1.7 → 1.4 |
| open it | 2.5 → 2.8 | 0.83 → 0.76 |
| plan with it | 4.0 → 1.1 | 0.03 → 0.005 |

Opening did not change; the difference is noise. With a million files, most of what remains is checking the manifest (1.4 to 2.1 s) and the plan (0.9 to 1.3 s) in `udm-core`, each on one thread.

## Compared with the limits

`limits`, the best of several runs, in MiB/s:

| operation | one thread | 20 threads |
| --- | ---: | ---: |
| read a cached file | 6400 | - |
| BLAKE3 | 4300 | 33 900 |
| FastCDC and BLAKE3 | 1340 | 10 200 |
| compress, Fast | 270 | 2720 |
| compress, Balanced | 180 | 1100 |
| compress, Maximum (a real program) | 4 | 32 |
| unpack, Balanced | 1440 | 10 500 |

- Packing 1 GiB of new content cannot take less than about 0.9 s of compression plus the time to write 731 MiB. It takes 1.5 s at best.
- Containers are written past the file cache: on an idle drive, 1 GiB took 0.54 to 0.59 s that way, and 1.3 to 1.5 s through the cache with the flush that has to follow. The first read of a new patch therefore comes from the drive.
- Verifying a 731 MiB patch, 1 GiB of content, takes 0.26 to 0.43 s with reading it. Unpacking alone needs 0.1 s.
- With the old folder at hand, only changed regions are read, so the 1 GiB insert/delete case takes 0.06 s.

## Whole operations

```sh
cargo test -p udm-engine --release --test whole_operations -- --ignored --nocapture
```

What a user waits for, through the interface of the engine: 5000 files, 4635 MB, of which half cannot be compressed; 4000 files of 4 to 64 KiB, 900 up to 3 MiB, and 100 of 8 to 50 MiB with two thirds of the data. The update replaces every twentieth of the smaller files, removes and adds 25 each, and rewrites one part in twenty of each large file. That is 261 MB of new blocks, but it touches 3123 MB of files, and every touched file is written anew as a whole. The program needs 15 GB in the folder for temporary files (`TMP`) and prints the time of every phase.

Windows 11 desktop, 20 hardware threads, consumer NVMe SSD with 3 % free space, NTFS, virus scanner on. MB are 10^6 bytes. Files that were just written are still in the file cache, so reading is as fast as hashing; a folder that was not used since the start of the computer takes as long as the drive needs to read what has to be read. Kept versions are on the same drive as the folder. The best and the worst of three runs. Of the repeated switches only those count that the drive took at full speed, see below. The rows about a friend come last, after 30 GB of writing, and include a slower drive; one update from a friend that met it at its worst took 94 s and is left out.

| operation | seconds | of which |
| --- | ---: | --- |
| add the folder, first scan | 0.66 to 0.67 | reading, cutting and hashing 7.9 GB/s |
| scan, nothing changed | 0.03 | |
| check every byte | 0.44 to 0.50 | 10 GB/s |
| create the patch, 191 MB | 1.1 | scanning the new folder 0.57, packing 0.50 |
| look at the patch | 0.02 | |
| preview the patch | 0.14 to 0.17 | |
| install it, keep the old version | 2.9 to 3.2 | rebuilding 1.6 to 2.2, keeping 0.14 to 0.16, reading back 0.28 to 0.31 |
| scan after it | 0.03 to 0.04 | |
| preview a switch to a kept version | 0.21 to 0.25, once 0.87 | asking which programs use the files 0.10 to 0.17 |
| switch, offline | 2.5 to 2.7 | rebuilding 1.6 to 1.7, keeping 0.12 to 0.14, reading back 0.28 |
| share a version | 0.05 to 0.09 | |
| preview a first install from a friend | 0.13 to 0.20 | fetching the file list |
| first install from a friend, 4635 MB | 22 to 31 | downloading 9.3 to 27, rebuilding 3.4 to 14 |
| preview an update from a friend | 0.15 to 0.17 | |
| install it, 261 MB to download | 3.5 to 3.8 | downloading 0.60, rebuilding 2.0 to 2.4 |

The process with both devices in it needed at most 416 MB of memory.

Compared with what is possible here:

- **Installing.** The drive alone writes one file of 2 GiB, with the flush, at 1560 MB/s, which would be 2.0 s for 3123 MB. Rebuilding and keeping take 1.7 to 1.8 s together on the unused drive, so writing several files at once is no slower than that. The rest are the scan that makes sure of the folder, the renames, and reading every written file back before the originals go.
- **From a friend.** Both devices are this computer: one drive is read, written as downloaded blocks, read again and written as files. Loopback carries 590 MB/s of such data, 7.9 s for all of it.
- **The drive gets slower while it is being written to.** Alone, with nothing else running, it took about 1400 MB/s for the first 20 GB, then 620, and at times only 90 to 240. One run of this benchmark writes almost 50 GB. Later switches in the same run therefore took 4 to 6 s, and those that met the drive at its worst 14 to 30 s, all of the difference in rebuilding and keeping.

What was wasted, and is not any more: after an update, the next scans did not trust files that had changed within the last seconds, and read everything that had just been written and verified once more. Installing now tells the scan cache.

| operation | before | after |
| --- | ---: | ---: |
| scan after an update | 0.44 | 0.03 |
| preview a switch right after an update | 0.60 to 1.36 | 0.21 to 0.25 |
| share the version just installed | 0.43 to 0.46 | 0.05 to 0.09 |
| preview an update after a first install | 1.24 | 0.15 to 0.17 |

## Where it does not help

- **Content that is new or recompressed.** Nothing can be reused, and the patch is as large as compressing the files. The manifest adds about 0.1 %.
- **Edits closer together than the chunk size** defeat chunks, and edits closer than the block size of a signature (2 to 64 KiB) defeat signature deltas. Only having the old folder helps then.
- **Many small files.** The manifest of the whole target travels in every patch, at about 70 bytes per small file. With 5 % of small files edited, a patch without per-file deltas is 13 % larger than compressing the changed files. Per-file deltas from the old folder more than make up for it.
- **Small chunks are not free.** 16 KiB chunks find more, but the manifest is four times as large as with 64 KiB, for every version kept.
- **Maximum effort** took 12 and 60 times as long as Balanced on the programs above, and saved a quarter.
