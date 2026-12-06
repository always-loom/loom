# Lokasi config & data
- Global: ~/.loom/config.toml, ~/.loom/.env
- Proyek: ./loom.toml, ./AGENTS.md
- Skills: ~/.loom/skills/, ./.loom/skills/
- Commands: ~/.loom/commands/*.md
- Agents: ~/.loom/agents/*.md
- Plugin: ~/.loom/plugins/, ~/.loom/loom.lock, ~/.loom/marketplaces/
- Plugin & lockfile: ~/.loom/plugins/, ~/.loom/loom.lock
- Sesi: ~/.loom/sessions.db
- Checkpoint: ~/.loom/checkpoints/
- Memori lintas sesi: ~/.loom/memory.sqlite3
- Audit tool: ~/.loom/audit.jsonl

Catatan lintas OS: `~` berarti `HOME` (Linux/macOS) atau `USERPROFILE` (Windows, mis. `C:\Users\nama\.loom`).
Direktori data dapat dipindah dengan env `LOOM_HOME`. Alasan keputusan: `docs/DESIGN_DECISIONS.md` #14.
