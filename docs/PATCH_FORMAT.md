# The `.udmpatch` and `.udmaddon` formats, version 1

Both files are the same container: a fixed prelude, a payload of blocks that hold hash-addressed blobs, and one metadata record. They differ in their magic number and in the metadata record. Implemented by `crates/patch`.

All fixed-width numbers are little-endian. Hashes are BLAKE3-256 (32 bytes). Compression is Zstandard.

## Layout

```text
offset 0      prelude            104 bytes
offset 104    block 0, block 1…  back to back, no gaps, no padding
meta_offset   metadata           meta_len bytes, up to the end of the file
```

## Prelude

| Offset | Size | Field |
| ---: | ---: | --- |
| 0 | 8 | magic: `UDMPATCH` or `UDMADDON` |
| 8 | 2 | format version, `1` |
| 10 | 2 | reserved, must be 0 |
| 12 | 4 | required features (below) |
| 16 | 8 | `meta_offset`: where the metadata starts; equals 104 + the stored size of all blocks |
| 24 | 8 | `meta_len`: stored size of the metadata; `meta_offset + meta_len` is the file size |
| 32 | 8 | `meta_raw_len`: size of the metadata record once unpacked |
| 40 | 32 | hash of the stored metadata bytes |
| 72 | 32 | hash of bytes 0..72 |

A reader refuses a file with a feature bit it does not know.

| Bit | Meaning |
| ---: | --- |
| 0 | a block or the metadata is a Zstandard frame |
| 1 | the plan uses Zstandard prefix deltas |
| 2 | the plan uses rolling-checksum deltas |

## Payload blocks

A block is the concatenation of one or more blobs. If the block table says `stored_len < raw_len`, the stored bytes are one Zstandard frame that unpacks to exactly `raw_len` bytes; if `stored_len == raw_len`, they are the blobs themselves. Writers gather blobs, in the order the target files need them, into blocks of at most 2 MiB; a larger blob has a block of its own.

A *blob* is either a chunk of a target file or a whole per-file delta. It is identified by the hash and length of its bytes. No blob appears twice.

## Metadata

`meta_raw_len == meta_len` means the stored bytes are the record; otherwise they are one Zstandard frame of it. The record is framed as everywhere in this project:

```text
record magic (8) | record version (u16, = 1) | body | hash of everything before (32)
```

| File | Record magic | Body |
| --- | --- | --- |
| `.udmpatch` | `UDMPMETA` | `PatchMeta` |
| `.udmaddon` | `UDMAMETA` | `PackageMeta` |

### Body encoding

The body is [postcard](https://postcard.jamesmunns.com/wire-format): fields in the order listed, no names or tags, no trailing bytes.

- `u8` is one byte. `u16`, `u32`, `u64` are unsigned LEB128 varints; `i64` is zigzag encoded first.
- A list is its count (varint) followed by the items. A string or byte string is its length (varint) followed by the bytes.
- `Option<T>` is `0`, or `1` followed by `T`. An enum is the variant number (varint) followed by that variant's fields.
- `Hash`, `BuildId` and `DeviceId` are 32 raw bytes. A UUID (`CollectionId`, `PackageId`) is the byte `16` and 16 bytes.
- `Path` is a string: `/`-separated, relative, valid on Windows, never inside `.udm`.

```text
PatchMeta    = base: BuildId, claims: [Claim], release: Option<Signed>, collection: Option<CollectionId>,
               target: Manifest, plan: Plan, table: Table
PackageMeta  = package: Package, table: Table

Table        = blocks: [Block], blobs: [Blob]
Block        = stored_len: u32, raw_len: u32, blobs: u32, hash: Hash      (hash of the stored bytes)
Blob         = hash: Hash, len: u32

Manifest     = chunking: (min: u32, avg: u32, max: u32), files: [File], empty_dirs: [Path]
File         = path: Path, size: u64, hash: Hash, attributes: u8, chunks: [(hash: Hash, len: u32)]

Plan         = base: BuildId, target: BuildId, files: [FilePlan], removals: [(path: Path, expected: Hash)],
               stats: ten u64 (unchanged files, unchanged bytes, added, modified, moved, removed files,
               reused bytes, needed blobs, needed bytes, staging bytes)
FilePlan     = 0 CopyOf    (path: Path, source: Path)
             | 1 Assemble  (path: Path, segments: [Segment])
             | 2 Delta     (path: Path, source: Path, source_hash: Hash, codec: Codec, delta: Blob)
Segment      = 0 Local (source: Path, offset: u64, len: u64) | 1 Blob (Blob)
Codec        = 0 ZstdPrefix | 1 Rolling

Claim        = build: BuildId, fact: Fact, source: Source, confidence: 0..3, contributor: Option<DeviceId>,
               recorded_unix: i64
Fact         = 0 Number(string) | 1 Name(string) | 2 ReleaseDate(year: u16, month: u8, day: u8) | 3 Notes(string)
Source       = 0 Release | 1 Launcher(string) | 2 Executable(Path) | 3 VersionFile(Path) | 4 FileTimes | 5 Person
Signed       = payload: bytes, signer: DeviceId, signature: bytes (64)

Package      = id: PackageId, name: string, version: Option<string>, notes: string,
               chunking: (min, avg, max), made_for: [BuildId], changes: [Change]
Change       = 0 Add (File) | 1 Replace (entry: File, original: Hash) | 2 Remove (path: Path, original: Hash)
```

The offsets of blocks and blobs are not stored. Block `n` starts where block `n - 1` ends; the first `blocks[0].blobs` entries of the blob table lie, in order, in block 0, the next ones in block 1, and so on. Overlapping or out-of-file ranges therefore cannot be expressed.

## Delta blobs

**ZstdPrefix** (codec 0): one Zstandard frame of the target file, compressed with the whole base file as a raw-content prefix (`ZSTD_CCtx_refPrefix`), and nothing after it. Base and target are each at most 32 MiB; a reader needs memory for both.

**Rolling** (codec 1): a sequence of packets until the end of the blob. A reader needs one packet and a small part of the base file at a time, whatever the size of the files.

```text
packet       = raw_len: u32 | stored_len: u32 | stored bytes
content      = control_len: u32 | differences_len: u32 | control | differences | inserted
```

These four numbers are fixed-width little-endian. The stored bytes are the content if `stored_len == raw_len`, or else one Zstandard frame of it. The content is at most 4 MiB, and `inserted` is what remains of it. `control` is a list of instructions, whose numbers are unsigned LEB128. Each starts with `length << 2 | kind`:

| Kind | Instruction | More in `control` | Effect |
| ---: | --- | --- | --- |
| 0 | copy | zigzag(offset − `end`) | appends `length` bytes of the base file from `offset` |
| 1 | insert | | appends the next `length` bytes of `inserted` |
| 2 | differ | | appends `length` bytes of the base file from `end`, each plus the next byte of `differences`, modulo 256 |

`end` is where the previous copy or differ of this packet stopped reading the base file, and 0 at the start of a packet. So packets do not depend on each other. Lengths are at least 1, everything read lies inside the base file, each packet has at least one instruction and uses up its `differences` and `inserted`, and together the packets produce exactly the target file's size.

Differences exist for programs: when code moves, addresses inside otherwise equal code change by small, regular amounts, which compress well once subtracted.

## What a reader checks

Before allocating for anything, and before any payload byte is read:

1. Magic, version, reserved bytes, features and the prelude hash.
2. `meta_offset >= 104`, `meta_offset + meta_len == file size`.
3. `meta_len <= meta_raw_len <= 3 GiB`, and `meta_raw_len <= 8 * meta_len + 8 MiB`. Writers store metadata that compresses better than that as it is.
4. The metadata hash, record magic, version and checksum; unpacking stops at `meta_raw_len`.
5. Each block: `0 < stored_len <= raw_len <= 256 MiB`; `raw_len <= 8 MiB` if it holds several blobs; `raw_len <= 40000 * stored_len + 64 KiB`; at least one blob.
6. Each blob: not empty, not listed twice; the blobs of a block add up to its `raw_len`; all blobs are assigned; the blocks end exactly at `meta_offset`.
7. Patch: the manifest is valid; claims (at most 256) are about the base or target build; the plan names that base and target, is in path order, builds only files of the target, with the right total size, from blobs that the table holds. A plan has at most as many pieces for a file as the file has chunks. A writer never needs more, and since the manifest comes first, a reader refuses a longer list by its count: pieces take five bytes in a patch and far more in memory. Lists of files, folders and changes are refused beyond 4,000,000 in the same way.
8. Add-on: the package is valid and the content of every added or replaced file is present.

A block's hash is verified before it is unpacked, and a blob's hash every time it is read. A plan is only returned for a local folder after `UpdatePlan::validate` against that folder's manifest. Rebuilt files are verified against the target manifest by the component that writes them.

The hashes protect against damage, not against a hostile author: who made a patch is established only by the signature on the release record it may carry, which is checked outside this format.

## Writing

The writer creates `.udm-<random>.partial` beside the output, leaves room for the prelude, writes the blocks, the metadata and then the prelude, flushes to disk and renames over the output. A file at the output path is therefore always complete. A crash can leave the partial file behind; it is never read and can be deleted.
