# rejoin-rs (GARNT TOOL REJOIN v2.7, พอร์ตจาก rejoin.py)

ติดตั้ง: termux-change-repo แล้ว curl -Ls https://raw.githubusercontent.com/Garnt024020806/RUST/main/setup.sh | bash
คำสั่งพิเศษ: `rejoin-rs update | watch | export-lang`

ไฟล์ข้อมูล (data/) ถูกดึงจาก rejoin.py ตรง ๆ: en.json (ตารางแปล EN 620 คำ), heartbeat.lua.tpl (เทมเพลต Lua)
config/cookie/log อยู่ที่ /sdcard/Download/RejoinTool เหมือนเดิม (config.json ใช้ร่วมกับเวอร์ชัน Python ได้)

ต่างจาก Python:
- merge config: เก็บ game_links และ fps_cap.accounts ไว้หลังเปิดใหม่ (ของ Python ทำหาย)
- update: เช็กเวอร์ชันอย่างเดียว (ไบนารีเขียนทับตัวเองจากไฟล์ .py ไม่ได้) / rollback ไม่มี
- เทสเครื่องข้อ CPU ใช้ลูปคำนวณเอง ไม่ใช่ SHA-256 คะแนนเทียบกับ Python ไม่ได้
- ไม่ใช้ rich: วาดตาราง/แผงสดเอง
