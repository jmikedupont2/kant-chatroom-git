#!/bin/bash
set -euo pipefail

# Usage: ./sync_ipfs_to_git.sh <cid> <nice-filename>
# Example: ./sync_ipfs_to_git.sh bafkreig2xfjzyrwqbqfsf52uerlvxbhypkaawrfbxelnqynstj2dkjlrja chatroom-filename.txt

CID=$1
NICE_NAME=$2

if [ -z "$CID" ] || [ -z "$NICE_NAME" ]; then
    echo "Usage: $0 <cid> <nice-filename>"
    exit 1
fi

# Download from IPFS
IPFS_URL="https://ipfs-public.jmikedupont2.workers.dev/loader#$CID"
echo "Downloading from IPFS: $IPFS_URL"

# Get file content
CONTENT=$(curl -s "$IPFS_URL" 2>/dev/null)
if [ -z "$CONTENT" ]; then
    echo "Error: Failed to download from IPFS: $IPFS_URL"
    exit 1
fi

# Create nice filename path
NICE_DIR=$(dirname "$NICE_NAME")
mkdir -p "$NICE_DIR"

# Save file with nice name
echo "$CONTENT" > "$NICE_NAME"
echo "Saved to $NICE_NAME"

# Git operations
cd "$(dirname "$NICE_NAME")"
git add "$(basename "$NICE_NAME")"
git commit -m "Add $NICE_NAME (mirrored from IPFS CID $CID)"
echo "Committed: $NICE_NAME"

# Optional: push to origin (if configured)
if git remote | grep -q origin; then
    git push origin main
    echo "Pushed to origin"
fi

echo "Successfully mirrored $CID -> $NICE_NAME"
