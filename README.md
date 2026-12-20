# Kant Chatroom Git Mirror

This repo mirrors the chatroom's IPFS content to git with nice, descriptive filenames.

## Contents

- `src/pastebin-zos/logs.rs` - Logs and bug report operations
- `src/pastebin-zos/lib.rs` - Core plugin logic with new log/bug report operations
- `manifest.json` - Plugin manifest with updated operations
- `sync_ipfs_to_git.sh` - Script to mirror IPFS content to git with nice names

## Sync Process

1. Users submit changes (via bug reports or other means)
2. These changes are mirrored from IPFS to git using the sync script
3. Files get nice names based on content (not raw CID hashes)

## Usage

To mirror IPFS content to git:

```bash
./sync_ipfs_to_git.sh <cid> <nice-filename>
```

This will:
1. Download the file from IPFS
2. Save it with the nice filename
3. Commit and push to git
4. Update the manifest if needed
