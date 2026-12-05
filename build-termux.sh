#!/bin/bash
# Build rejoin-rs inside Termux (ต้องใช้เน็ตครั้งแรกเพื่อโหลด crates)
pkg install -y rust clang make pkg-config openjdk-17 tsu libsqlite 2>/dev/null
cd "$(dirname "$0")" && cargo build --release && cp target/release/rejoin-rs "$HOME/rejoin-rs" && echo "เสร็จ: รัน  ~/rejoin-rs"
