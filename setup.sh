#!/bin/bash
termux-setup-storage
yes | pkg update
yes | pkg upgrade
pkg install tsu libexpat openssl openjdk-17 curl -y
curl -fL "https://github.com/Garnt024020806/RUST/releases/latest/download/rejoin-rs" -o /sdcard/Download/rejoin-rs \
  && cp /sdcard/Download/rejoin-rs "$HOME/rejoin-rs" && chmod +x "$HOME/rejoin-rs" \
  && echo "ติดตั้งเสร็จ: /sdcard/Download/rejoin-rs (สำเนาที่ใช้รัน: $HOME/rejoin-rs)"