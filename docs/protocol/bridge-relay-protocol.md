# LightBurn Bridge Relay Protocol (`TCP :5005` ↔ `UDP :50200 / :40200`)

This document specifies the wire protocol spoken between **LightBurn Desktop** and the **LightBurn Bridge** relay service (`lbrelay`), as observed in `LightBurnBridge-v1.0-RC4` (internal relay protocol version `1.0`).

---

## 1. Network Endpoints & Socket Semantics

### Client-Facing (LightBurn Desktop ↔ Bridge)
| Parameter | Value | Notes |
|---|---|---|
| Transport | TCP (IPv4) | Reliable stream over Wi-Fi / LAN |
| Bind Address | `0.0.0.0:5005` | Single listening socket, backlog `1` |
| Concurrency | **1 active session at a time** | Reference relay accepts one TCP client, serves it until disconnect/error, closes all sockets, then returns to `accept()` |
| `TCP_NODELAY` | `1` (enabled) | Disables Nagle's algorithm to keep command/ACK latency low |
| `SO_SNDBUF` | `4096` bytes | Small outbound buffer |
| `SO_RCVBUF` | `32768` bytes | Allows LightBurn to pipeline bulk job chunks over TCP while bridge paces UDP |

### Controller-Facing (Bridge ↔ Ruida DSP)
Two separate IPv4 UDP sockets are created per TCP session:

| Socket | Local Bind | Remote Target | Buffer / Mode | Purpose |
|---|---|---|---|---|
| `outSock` | Ephemeral port (unbound) | `<laser_ip>:50200` | Blocking send | Sends raw Ruida UDP datagrams to controller |
| `inSock` | `0.0.0.0:40200` | Any (Ruida replies to host `:40200`) | Non-blocking, `recvfrom(1024)` | Receives ACKs and query responses from Ruida |

> **Critical Ruida quirk:** Regardless of the ephemeral source port used by `outSock`, Ruida controllers always send UDP replies to destination port **`40200`** on the sender's IP. Therefore only one process/session on a given host IP may own UDP `:40200` at a time.

---

## 2. TCP Wire Framing

All messages in both directions over TCP `:5005` use a **3-byte binary header** followed immediately by a raw payload:

```text
 0                   1                   2                   3
 0 1 2 3 4 5 6 7 8 9 0 1 2 3 4 5 6 7 8 9 0 1 2 3 4 5 6 7 8 9 0 1
+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+
|  PacketType   |          Length (uint16, Big-Endian)          |
+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+
|                    Payload (Length bytes)                     |
~                                                               ~
+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+
```

| Field | Size | Encoding | Description |
|---|---|---|---|
| `PacketType` | 1 byte | ASCII byte | `'L'` (`0x4C`) = Laser datagram; `'P'` (`0x50`) = Ping / version probe |
| `Length` | 2 bytes | `u16` big-endian | Byte length of `Payload`: `(b[1] << 8) | b[2]`. Must be `>= 1` in reference relay. |
| `Payload` | `Length` bytes | Raw bytes | For `'L'`, an already-swizzled, 2-byte-checksummed Ruida UDP datagram. |

### Packet Types

#### `0x50` (`'P'`) — Ping / Discovery Probe
Used by LightBurn to verify that a host listening on TCP `:5005` is a LightBurn Bridge and check its relay protocol version.

- **Client → Bridge:**
  - `PacketType = 0x50` (`'P'`)
  - `Length >= 1` *(required by reference relay's `packetLen != 0` guard)*
  - `Payload`: arbitrary `Length` bytes (to be verified in live capture)
- **Bridge → Client:**
  - Fixed **5-byte response**:
    ```text
    50 00 02 01 00
    'P'  len=2  major=1  minor=0
    ```
  - Encoded as `b"P\x00\x02" + bytes([major, minor])`, where `RuidaRelay.version = (1, 0)`.

> **Reference implementation quirk:** After responding to `'P'`, the reference Python relay does *not* reset `packetLen` or `packet`, assuming the client disconnects immediately after receiving the 5-byte version reply. In `lbb-enhanced`, we should cleanly reset frame state after replying so both one-shot probes and persistent ping/keepalive connections work cleanly.

#### `0x4C` (`'L'`) — Laser Data Relay
Carries raw Ruida UDP datagrams transparently between LightBurn and the Ruida controller. LightBurn performs all Ruida `.rd` compilation, swizzling, and 2-byte UDP checksum generation; the bridge relays the exact payload bytes to UDP `:50200` and relays controller responses from UDP `:40200` back wrapped in `'L'` frames.

---

## 3. Session State Machine & Flow Control

The core relay loop (`select()` with `1.0 s` timeout on `inSock` and `serv`) maintains the following per-connection state:

| Variable | Initial Value | Role |
|---|---|---|
| `packet` | `b""` | Partial TCP read buffer (header or payload) |
| `packetLen` | `0` | Expected payload length (`0` means reading 3-byte header) |
| `lastLen` | `0` | Payload length of the most recently sent `'L'` UDP datagram |
| `packetType` | `0x4C` (`'L'`) | Packet type of current frame (reused as reply header type) |
| `ackValue` | `b""` | Dynamically learned 1-byte Ruida ACK value (e.g., `0xC6`) |
| `gotAck` | `true` | Stop-and-wait gate; TCP reads are paused whenever `gotAck == false` |
| `lastTime` | `now()` | Timestamp of last UDP send, used for 6-second timeout detection |

### Step-by-Step Rules

1. **Stop-and-Wait TCP Backpressure (`gotAck` gate):**
   - The relay **only reads from the LightBurn TCP socket when `gotAck == true`**.
   - While waiting for the Ruida controller to ACK the in-flight UDP datagram (`gotAck == false`), incoming TCP frames remain buffered in the kernel TCP receive buffer (`SO_RCVBUF = 32768`) and TCP flow control automatically paces LightBurn.

2. **Outbound `'L'` Frame Handling (TCP → UDP):**
   - Once all `Length` payload bytes are assembled:
     1. Send `packet` verbatim via `outSock.sendto(packet, (laser_ip, 50200))`.
     2. Set `lastLen = packetLen`, `packetLen = 0`, `packet = b""`.
     3. Set `lastTime = now()` and `gotAck = false`.

3. **Inbound Ruida UDP Handling (UDP → TCP):**
   When `inSock` receives datagram `data` (`1..=1024` bytes):
   - **Rule A — Conditional Forwarding (ACK Suppression Optimization):**
     ```text
     IF len(data) > 1 OR lastLen <= 500:
         send TCP header: [packetType, (len(data) >> 8), (len(data) & 0xFF)]
         send TCP body:   data
     ```
     - **Why this exists:** During bulk `.rd` job uploads, LightBurn sends large chunks (`> 500` bytes, typically ~1000–1472 bytes) continuously over TCP without waiting for Wi-Fi round-trip ACKs on each chunk. Suppressing the 1-byte Ruida ACK on `lastLen > 500` eliminates Wi-Fi RTT stalls while the bridge still enforces strict per-datagram ACK lockstep over low-latency wired Ethernet!
     - For small commands (`lastLen <= 500`) or multi-byte query replies (`len(data) > 1`), the response is always forwarded back to LightBurn over TCP.
   - **Rule B — Dynamic 1-Byte ACK Learning & Verification:**
     ```text
     IF len(data) == 1:
         IF ackValue is empty:
             ackValue = data        // Learn ACK byte (typically 0xC6) from first 1-byte reply
             gotAck = true
         ELSE IF data[0] != ackValue[0]:
             // Non-ACK (e.g., 0x46 checksum error / controller busy / abort)
             log warning "Non-ack received"
             CLOSE TCP session immediately
         ELSE:
             gotAck = true
     ```
   - Note: If `len(data) > 1`, `gotAck` is **not** changed by that datagram alone; the relay expects a 1-byte ACK (or client disconnect). *(Verify exact Ruida multi-byte query behavior during Phase 0.2 live captures.)*

4. **Timeout & Disconnect Rules:**
   - **Laser timeout:** If `gotAck == false` and `now() - lastTime > 6.0` seconds → log `"Laser timeout error"` and **close the TCP session**.
   - **TCP EOF / error:** If `serv.recv()` returns `0` bytes or `serv` appears in `exceptional` → close `serv`, `outSock`, `inSock`, and return to listening for the next connection.
   - **Unhandled `PacketType`:** Any type other than `'L'` or `'P'` logs `"unhandled packet type ..."` without forwarding to UDP.

---

## 4. Protocol Flow Diagrams

### A. Discovery / Version Probe
```mermaid
sequenceDiagram
    participant LB as LightBurn Desktop
    participant BR as Bridge (TCP :5005)
    LB->>BR: TCP Connect (:5005)
    LB->>BR: Frame: ['P', len_hi, len_lo, payload...]
    BR->>LB: Frame: ['P', 0x00, 0x02, 0x01, 0x00] (v1.0)
    LB->>BR: TCP Close
```

### B. Small Control Command / Query (`lastLen <= 500`)
```mermaid
sequenceDiagram
    participant LB as LightBurn Desktop
    participant BR as Bridge (:5005 / :40200)
    participant RD as Ruida DSP (:50200)
    LB->>BR: Frame: ['L', 0x00, 0x06, <swizzled+csum cmd>]
    Note over BR: gotAck = false, lastLen = 6
    BR->>RD: UDP :50200 <swizzled+csum cmd>
    RD-->>BR: UDP :40200 [0xC6] (1-byte ACK)
    Note over BR: Learn ackValue=0xC6, gotAck=true<br/>Forward because lastLen <= 500
    BR->>LB: Frame: ['L', 0x00, 0x01, 0xC6]
    opt Multi-byte query reply
        RD-->>BR: UDP :40200 <reply bytes>
        BR->>LB: Frame: ['L', len_hi, len_lo, <reply bytes>]
    end
```

### C. Bulk `.rd` Job Streaming (`lastLen > 500`, ACK Suppression Active)
```mermaid
sequenceDiagram
    participant LB as LightBurn Desktop
    participant BR as Bridge (:5005 / :40200)
    participant RD as Ruida DSP (:50200)
    LB->>BR: Frame 1: ['L', len=1024, chunk_1]
    LB->>BR: Frame 2: ['L', len=1024, chunk_2] (pipelined in TCP buffer)
    Note over BR: Pause TCP reads while waiting for chunk_1 ACK
    BR->>RD: UDP :50200 chunk_1
    RD-->>BR: UDP :40200 [0xC6]
    Note over BR: ACK matches 0xC6 -> gotAck=true<br/>Suppressed (not sent to LB because len==1 && lastLen>500)
    BR->>RD: UDP :50200 chunk_2
    RD-->>BR: UDP :40200 [0xC6]
    Note over BR: Suppressed -> ready for chunk_3
```

### D. NAK or Laser Timeout Failure
```mermaid
sequenceDiagram
    participant LB as LightBurn Desktop
    participant BR as Bridge (:5005 / :40200)
    participant RD as Ruida DSP (:50200)
    LB->>BR: Frame: ['L', len=1024, chunk_n]
    BR->>RD: UDP :50200 chunk_n
    alt Controller sends NAK (e.g. 0x46 != learned 0xC6)
        RD-->>BR: UDP :40200 [0x46]
        Note over BR: Non-ack received -> close TCP session
        BR-xLB: TCP Close
    else No UDP reply within 6.0s
        Note over BR: Laser timeout error -> close TCP session
        BR-xLB: TCP Close
    end
```

---

## 5. Discovery Mechanism

Inspection of the official image confirms there is **no custom UDP discovery daemon and no custom Avahi service XML** in `/etc/avahi/services/`. Discovery relies on:
1. Standard mDNS hostname resolution (`avahi-daemon`, hostname `lightburnbridge` → `lightburnbridge.local`).
2. TCP `:5005` `'P'` probe handshake returning `P\x00\x02\x01\x00` (LightBurn scans the LAN subnet / target IP on port `5005` and verifies the `'P'` version response).

---

## 6. Design Implications for `lbb-enhanced` (Rust)

To remain **100% wire-compatible** with LightBurn Desktop while improving reliability and enabling observability:

1. **Exact Wire Compatibility:**
   - Implement the exact 3-byte `[Type][u16 BE Len][Payload]` framing on TCP `:5005` (configurable port, default `5005`).
   - Respond to `'P'` with `b"P\x00\x02\x01\x00"`, and cleanly reset parser state afterward.
   - Preserve the `TCP_NODELAY`, stop-and-wait UDP lockstep, dynamic 1-byte ACK verification, `len > 1 || last_len <= 500` ACK suppression rule, and 6-second timeout (configurable).
2. **Improvements Over Reference Relay:**
   - **Coalesced TCP writes:** Write `[hdr + data]` in a single buffer/write call instead of two separate `send()` calls.
   - **Clean probe handling while busy:** Consider whether a quick `'P'` discovery probe arriving from another client while a laser session is active can be answered immediately without disturbing the active `'L'` session (since `'P'` never touches UDP `:40200`!).
   - **Zero-copy Passive DPI Tap:** Clone/tap outbound `'L'` payloads and inbound UDP replies onto an async channel (`tokio::sync::broadcast`) *off the critical relay path* for Ruida unswizzling, job parsing, Prometheus/OTLP metrics, Loki job events, and live Web UI visualization.
   - **Optional Local Retransmit Mode (Experimental/Configurable):** In the reference bridge, any `0x46` NAK immediately tears down the TCP session; in `lbb-enhanced` we should default to exact reference behavior, with an optional configurable local-retry experiment if verified safe on real Ruida hardware.
   - **Safe Idle Status Poller:** Since `bridge-core` owns UDP `:40200` exclusively, an internal status poller can safely query Ruida position/state/interlocks when no LightBurn TCP session is active, yielding immediately on incoming TCP `:5005` connections.
   - **Multi-Laser Ready:** Bind multiple TCP ports (e.g., `5005`, `5015`, ...) or virtual interfaces if managing more than one Ruida controller, noting that each Ruida controller on the same host needs either a distinct local IP (since Ruida replies to `:40200`) or serialized access.
