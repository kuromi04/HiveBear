<p align="center">
  <img src="assets/banner.png" alt="HiveBear Banner" width="100%" />
</p>

<p align="center">
  <em>
    <strong>Welcome to the Den.</strong> HiveBear is built by people who think AI should be for everyone - not just people with deep pockets and top-shelf hardware. Share your spare compute, contribute code, help someone get started, or just hang out. The pack looks after its own.
  </em>
</p>

<p align="center">
  <em>
    <strong>Bienvenido a la Guarida.</strong> HiveBear está construido por personas que creen que la IA debería ser para todos, no solo para quienes tienen hardware de gama alta. Comparte tu poder de cómputo libre, contribuye con código, ayuda a alguien a empezar, o simplemente pasa el rato. La manada cuida de los suyos.
  </em>
</p>

<p align="center">
  <em>Patched, Enhanced & Maintained by <a href="https://github.com/kuromi04">@kuromi04</a></em>
</p>

<p align="center">
  <a href="https://github.com/kuromi04/TermuxHiveBear"><img src="https://img.shields.io/badge/Termux-Supported-brightgreen?logo=android" alt="Termux Support" /></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue.svg" alt="MIT License" /></a>
  <a href="https://github.com/kuromi04/HiveBear/releases/latest"><img src="https://img.shields.io/badge/release-v0.2.47-cyan.svg" alt="Latest Release" /></a>
  <a href="https://github.com/kuromi04/HiveBear/actions/workflows/release.yml"><img src="https://img.shields.io/github/actions/workflow/status/kuromi04/HiveBear/release.yml?label=release%20build" alt="Release build" /></a>
  <a href="https://kuromi04.github.io/HiveBear/"><img src="https://img.shields.io/badge/Official%20Website-Online-ff007f.svg" alt="Official Website" /></a>
  <a href="docs/KARMA_SPEC.md"><img src="https://img.shields.io/badge/Karma%20Spec-Ed25519%20v1-3b82f6.svg" alt="Karma Technical Spec" /></a>
</p>

<p align="center">
  <strong>Direct Downloads (latest release):</strong><br>
  <a href="https://github.com/kuromi04/HiveBear/releases/latest/download/HiveBear-x64-setup.exe"><img src="https://img.shields.io/badge/Windows-Download%20.exe-0078D6?logo=windows&logoColor=white" alt="Download Windows .exe" /></a>
  <a href="https://github.com/kuromi04/HiveBear/releases/latest/download/HiveBear.dmg"><img src="https://img.shields.io/badge/macOS-Download%20.dmg-000000?logo=apple&logoColor=white" alt="Download macOS .dmg" /></a>
  <a href="https://github.com/kuromi04/HiveBear/releases/latest/download/HiveBear-x86_64.AppImage"><img src="https://img.shields.io/badge/Linux-Download%20.AppImage-FCC624?logo=linux&logoColor=black" alt="Download Linux .AppImage" /></a>
  <a href="https://github.com/kuromi04/HiveBear/releases/latest/download/HiveBear-arm64.apk"><img src="https://img.shields.io/badge/Android-APK%20ARM64%20(40MB)-3DDC84?logo=android&logoColor=white" alt="Download Android ARM64 APK" /></a>
  <a href="https://github.com/kuromi04/HiveBear/releases/latest/download/HiveBear.apk"><img src="https://img.shields.io/badge/Android-APK%20Universal-2EA44F?logo=android&logoColor=white" alt="Download Android Universal APK" /></a>
</p>

<p align="center">
  <a href="#english">🇬🇧 English</a> | <a href="#español">🇪🇸 Español</a> | <a href="https://kuromi04.github.io/HiveBear/">🌐 Web Oficial</a> | <a href="docs/HOW_IT_WORKS.md">🧠 Cómo Funciona</a>
</p>

---

<a name="english"></a>
## 🇬🇧 English Documentation

- ⚖️ **Anti-Cheat Karma & Priority Queue:** Fair-share incentive network. Nodes gain **Karma Points** by sharing verified compute (TFLOPS). High-karma nodes receive VIP Tier 1 priority matchmaking when requesting heavy inference from the mesh.
- 🔐 **Dual-Verification Proof-of-Work:** Cryptographic work receipts with anti-replay protection prevent malicious nodes from spoofing token counts.
- 📖 **New Visual Documentation:** Read our [Beginner's Guide to HiveBear P2P Magic](docs/HOW_IT_WORKS.md).
- 🚀 **hivebear-coordinator (P2P Signaling Server):** Dedicated, lightweight Rust HTTP server with Docker support to coordinate P2P mesh discovery, STUN hole-punching, and swarm matchmaking worldwide.
- 🛡️ **Cybersecurity Hardened:** Mitigated Denial-of-Service (DoS) and memory leak risks by bounding signal buffers (max 50 queue per peer) and cleaning inactive state.
- 📱 **Native Android APK (`v0.2.47`):** Dual signed (v1 + v2), responsive edge-to-edge UI, pure Rust Candle engine, WiFi Multicast discovery, and direct P2P LAN + 4G/5G HTTPS Relay connection to desktop nodes.
- 🔗 **Direct LAN P2P Offloading:** Stream tokens directly from desktop nodes to phones via local WiFi IP with QUIC TLS 1.3 even when offline or when cloud coordinators are unreachable.
- 📱 **Termux & Mobile Integration ([TermuxHiveBear](https://github.com/kuromi04/TermuxHiveBear)):** Seamlessly connect Android smartphones running Termux to your desktop AI mesh network.
- 📥 **HF Nested Path Download Fix:** Resolved `OS error 3` path errors when downloading HuggingFace models with subdirectories (`Q4_K_M/model.gguf`).
- ⚡ **Resilient Stream Downloads:** Added automatic reconnect and chunk resume logic with HTTP `Range` headers.
- 💬 **Chat Persistence:** Conversations persist across app restarts and tab navigation with SQLite.
- 🤖 **Chat with AI Models:** Built-in chat interface to talk directly with distributed LLMs locally and across the mesh network.

---

### 📸 Official Screenshots (`v0.2.47` — Desktop `.exe` & Android `.apk`)

| 🪟 Desktop Dashboard & Live Karma | 🌐 P2P Mesh & Karma Leaderboard | 📱 Android APK (`PC Mesh` & Local GGUF) |
| :---: | :---: | :---: |
| <img src="assets/screenshot-desktop-dashboard.png" alt="Desktop Dashboard" width="320" /> | <img src="assets/screenshot-desktop-mesh.png" alt="P2P Mesh Leaderboard" width="320" /> | <img src="assets/screenshot-mobile-apk.png" alt="Android APK Chat" width="180" /> |

---

### 💎 Dual Economy & Monetization Model (`Proof-of-Inference` + VIP Plans)

HiveBear uses a **Dual Economy** so everyone can access heavy AI models — whether you own a powerful GPU or only a smartphone:

| Tier / Plan | Price | How it Works | Priority & Perks |
| :--- | :---: | :--- | :--- |
| **🌱 Community & P2P Miner** | **$0 / forever** | Run local GGUF models, connect mobile ↔ PC over local Wi-Fi (**0 Karma cost**), or share spare compute to earn **+1 Karma per 10 tokens** served (Ed25519 signed `WorkReceipt`). | Reach `CONTRIBUTOR` at **1 Karma** and `VIP_ALPHA` for free at **2,000 Karma**. |
| **👑 Pro Pass (VIP Direct)** | **$9.99 / mo** | For mobile/laptop users without a dedicated GPU who want instant priority without mining. | Instant **`VIP_ALPHA`** queue rank + **+5,000 Karma/mo** allowance for global swarm GPUs. |
| **🛡️ Team / Enterprise Hive** | **$19 / seat / mo** | Isolated private P2P coordinator + shared company GPU pool (Zero-Data-Leakage). | Private Hive mesh, shared team Karma ledger, OpenAI/Ollama local API keys & SLA. |

---

### 🌐 Architecture

```
                               ┌─────────────────────────────────────────┐
                               │     HiveBear Coordination Server        │
                               │        (hivebear-coordinator)           │
                               │  https://your-vps.com:7879 / Docker     │
                               └──────────────────┬──────────────────────┘
                                                  │ Handshake & PEX
                      ┌───────────────────────────┴───────────────────────────┐
                      ▼                                                       ▼
       💻 Windows / Mac / Linux PC                             📱 Android Phone (TermuxHiveBear)
       (Runs Layers 1 to 40 of 70B Model)                       (Runs Layers 41 to 60 or Draft Model)
                      ▲                                                       ▲
                      └───────────── Direct P2P Encrypted QUIC Stream ────────┘
```

---

### 🔌 Mesh / Coordination Server (troubleshooting)

The desktop and mobile apps join the mesh automatically at launch when `mesh.enabled` and `mesh.auto_join`
are true (both default to `true`) — you no longer need to press "Join" on the Mesh page.

- **Default coordinator (HTTPS TLS):** `https://34-63-209-220.sslip.io` (backed by Caddy + Let's Encrypt SSL on port 443, with legacy `http://34.63.209.220` also active for backward compatibility). It can be changed at any time in
  **Settings → Mesh → Coordination Server**; the URL is normalized and validated before it is used.
- **Self-hosting:** run the coordinator on any host reachable by all your nodes (or enable automatic free HTTPS with `scripts/enable-https-sslip.sh`), then point the app at it:

  ```bash
  cargo run --release -p hivebear-coordinator -- --port 7879
  # or, with Docker:  docker run -p 7879:7879 hivebear-coordinator
  # then set coordination_server = "https://YOUR-DOMAIN"
  ```
- **`peers: 0` is expected on an empty network.** A node only appears once a *second* node registers and
  heartbeats to the same coordinator. Check the live registry from any machine:

  ```bash
  curl https://34-63-209-220.sslip.io/dashboard     # {"nodes":[...],"total_active_nodes":N}
  ```
- **Android:** release APKs are built with `usesCleartextTraffic="true"` because a plain-`http://`
  coordinator is blocked by Android's API 28+ default policy. Keep that flag if you self-host over HTTP.

---

### ⚡ 1-Line Universal Dependency Installer

Before building, install all required dependencies automatically:

- **Linux / Android (Termux) / macOS:**
  ```bash
  curl -fsSL https://raw.githubusercontent.com/kuromi04/HiveBear/main/scripts/setup.sh | bash
  ```
- **Windows (PowerShell as Administrator):**
  ```powershell
  irm https://raw.githubusercontent.com/kuromi04/HiveBear/main/scripts/setup.ps1 | iex
  ```

---

### 🖥️ Platform-Specific Setup Guide

#### 📱 Android (Termux)
> ⚠️ **IMPORTANT:** Never install Termux from Google Play or F-Droid! Always use the official releases from the [official Termux GitHub repository](https://github.com/termux/termux-app/releases).

1. Download and install the latest APK (`termux-app_..._universal.apk`) from [termux-app releases](https://github.com/termux/termux-app/releases).
2. Open Termux and run the auto-installer:
   ```bash
   curl -fsSL https://raw.githubusercontent.com/kuromi04/HiveBear/main/scripts/setup.sh | bash
   ```
3. Clone and run [TermuxHiveBear](https://github.com/kuromi04/TermuxHiveBear):
   ```bash
   git clone https://github.com/kuromi04/TermuxHiveBear.git
   cd TermuxHiveBear
   cargo build --release
   ./target/release/hivebear contribute --coordinator http://YOUR-VPS-IP:7879 --port 7878
   ```

#### 🐧 Linux (Ubuntu / Debian / Fedora / Arch)
1. Install dependencies:
   ```bash
   curl -fsSL https://raw.githubusercontent.com/kuromi04/HiveBear/main/scripts/setup.sh | bash
   ```
2. Build Desktop application:
   ```bash
   git clone https://github.com/kuromi04/HiveBear.git
   cd HiveBear/apps/desktop
   npm install
   npx @tauri-apps/cli build
   ```
3. AppImage/deb will be in `target/release/bundle/`.

#### 🪟 Windows (10 / 11)
1. In PowerShell:
   ```powershell
   git clone https://github.com/kuromi04/HiveBear.git
   cd HiveBear\apps\desktop
   npm install
   npx @tauri-apps/cli build
   ```
2. The setup installer will be generated at:
   `target/release/bundle/nsis/HiveBear_<version>_x64-setup.exe`

#### 🍏 macOS (Apple Silicon M1/M2/M3/M4 & Intel)
1. Install dependencies & build:
   ```bash
   xcode-select --install
   git clone https://github.com/kuromi04/HiveBear.git
   cd HiveBear/apps/desktop
   npm install
   npx @tauri-apps/cli build --target universal-apple-darwin
   ```

---

<a name="español"></a>
## 🇪🇸 Documentación en Español

### 🛠️ Mejoras y Parches de esta Edición (por @kuromi04)
- ⚖️ **Sistema de Karma Anti-Trampas y Cola VIP:** Red de incentivos justos. Los nodos ganan **Puntos de Karma** compartiendo cómputo verificado (TFLOPS). Los nodos con alto Karma obtienen prioridad VIP Tier 1 cuando necesitan procesar consultas pesadas desde su celular u ordenador.
- 🔐 **Doble Verificación Criptográfica (Proof-of-Work):** Recibos de trabajo firmados con protección anti-replay para evitar que nodos maliciosos falsifiquen cómputo o inflen puntos.
- 📖 **Nueva Documentación Visual:** Lee nuestra [Guía para principiantes: Cómo funciona la Magia P2P](docs/HOW_IT_WORKS.md).
- 🚀 **Servidor Coordinador P2P (`hivebear-coordinator`):** Servidor HTTP ultraligero en Rust con Docker para señalización, STUN hole-punching y emparejamiento de nodos global.
- 🛡️ **Seguridad Mejorada:** Prevención de ataques DoS y fugas de memoria con buffers acotados (máximo 50 mensajes en cola por nodo) y purga automática de nodos inactivos.
- 📱 **APK Nativo para Android (`v0.2.45`):** Doble firma (v1 + v2) para instalación universal, interfaz responsive edge-to-edge, motor puro Rust Candle, auto-descubrimiento WiFi Multicast y conexión directa a PCs.
- 🔗 **Inferencia Directa P2P en Red Local (LAN):** Chatea en tu móvil usando el poder de procesamiento y modelos de tu PC vía WiFi (IP local) con cifrado QUIC TLS 1.3, sin depender de internet ni servidores coordinadores caídos.
- 📱 **Integración Móvil Android ([TermuxHiveBear](https://github.com/kuromi04/TermuxHiveBear)):** Conecta cualquier smartphone Android a la red distribuida de IA.
- 📥 **Corrección de Rutas Anidadas HF:** Solución al error `OS error 3` al descargar modelos de HuggingFace en subdirectorios.
- ⚡ **Descargas Reanudables:** Reconexión y reanudación automática si se corta el enlace con el servidor de descarga mediante encabezados HTTP `Range`.
- 💬 **Persistencia de Chat:** Conversaciones guardadas automáticamente con SQLite local.

---

### ⚡ Instalador de Dependencias en 1 Sola Línea

Instala todos los requisitos previos automáticamente según tu sistema:

- **Linux / Android (Termux) / macOS:**
  ```bash
  curl -fsSL https://raw.githubusercontent.com/kuromi04/HiveBear/main/scripts/setup.sh | bash
  ```
- **Windows (PowerShell como Administrador):**
  ```powershell
  irm https://raw.githubusercontent.com/kuromi04/HiveBear/main/scripts/setup.ps1 | iex
  ```

---

### 🖥️ Guía de Instalación por Dispositivo

#### 📱 Android (Termux)
> ⚠️ **IMPORTANTE:** Nunca descargues Termux de Google Play (desactualizado) ni de F-Droid si buscas la versión más reciente y compatible. Descárgalo directamente desde el [Repositorio Oficial de Termux en GitHub](https://github.com/termux/termux-app/releases).

1. Descarga e instala el APK (`termux-app_..._universal.apk`) desde [Releases Oficiales de Termux](https://github.com/termux/termux-app/releases).
2. Abre Termux y ejecuta el instalador automático:
   ```bash
   curl -fsSL https://raw.githubusercontent.com/kuromi04/HiveBear/main/scripts/setup.sh | bash
   ```
3. Clona y ejecuta [TermuxHiveBear](https://github.com/kuromi04/TermuxHiveBear):
   ```bash
   git clone https://github.com/kuromi04/TermuxHiveBear.git
   cd TermuxHiveBear
   cargo build --release
   ./target/release/hivebear contribute --coordinator http://TU-IP-VPS:7879 --port 7878
   ```

#### 🐧 Linux (Ubuntu, Debian, Fedora, Arch)
1. Instala las dependencias del sistema:
   ```bash
   curl -fsSL https://raw.githubusercontent.com/kuromi04/HiveBear/main/scripts/setup.sh | bash
   ```
2. Compila la aplicación:
   ```bash
   git clone https://github.com/kuromi04/HiveBear.git
   cd HiveBear/apps/desktop
   npm install
   npx @tauri-apps/cli build
   ```
3. El archivo `.AppImage` o `.deb` se creará en `target/release/bundle/`.

#### 🪟 Windows (10 / 11)
1. Abre PowerShell o CMD:
   ```powershell
   git clone https://github.com/kuromi04/HiveBear.git
   cd HiveBear\apps\desktop
   npm install
   npx @tauri-apps/cli build
   ```
2. El instalador ejecutable estará listo en:
   `target/release/bundle/nsis/HiveBear_<version>_x64-setup.exe`

#### 🍏 macOS (Apple Silicon M1/M2/M3/M4 & Intel)
1. Instala herramientas de compilación y empaqueta:
   ```bash
   xcode-select --install
   git clone https://github.com/kuromi04/HiveBear.git
   cd HiveBear/apps/desktop
   npm install
   npx @tauri-apps/cli build --target universal-apple-darwin
   ```

---

## 📄 License / Licencia

MIT License. Enhanced, patched and maintained by [@kuromi04](https://github.com/kuromi04).
