#!/bin/bash
termux-setup-storage && yes | pkg update && yes | pkg upgrade && pkg install tsu libexpat openssl openjdk-17 curl -y && curl -fL "https://github.com/Garnt024020806/RUST/releases/latest/download/rejoin-rs" -o "$HOME/rejoin-rs.new" && chmod +x "$HOME/rejoin-rs.new" && mv "$HOME/rejoin-rs.new" "$HOME/rejoin-rs" && echo "ติดตั้งเสร็จ: $HOME/rejoin-rs"
