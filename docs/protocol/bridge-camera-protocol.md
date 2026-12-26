# LightBurn Bridge Camera Protocol (`TCP :5006`)

> **Status in official `v1.0-RC4` image:** Present as `/root/LBBridge/lbcamera.pyc` + `LBBridge/camera.pyc`, **not enabled** as a systemd service in RC4.
> **Status in `lbb-enhanced`:** Deferred to post-v1; documented here for completeness and future compatibility.

---

## 1. Transport & Concurrency

- **Bind Address:** `0.0.0.0:5006` (TCP IPv4, non-blocking, `listen(1)`).
- **Concurrency:** Supports **multiple simultaneous TCP clients** tracked in a single `select()` loop (`1.0 s` timeout).
- **Capture Pipeline:**
  - Opens V4L2/OpenCV USB camera (`index = -1`, default device).
  - Requires raw `MJPG` fourcc mode (`CAP_PROP_CONVERT_RGB = 0.0`) so JPEG frames are captured directly from the camera without RGB decode/re-encode overhead.
  - Requests resolution `120000 x 120000` so the camera driver clamps to its maximum supported resolution.
  - Generates thumbnails from the raw MJPG frame via `TurboJPEG.scale_with_quality(scaling_factor=(1, 4), quality=70)`.

---

## 2. Wire Framing

Every message uses a **5-byte binary header** followed by raw JPEG bytes (for server → client frames):

```text
 0                   1                   2                   3
 0 1 2 3 4 5 6 7 8 9 0 1 2 3 4 5 6 7 8 9 0 1 2 3 4 5 6 7 8 9 0 1
+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+
|  FrameType    |                Size (uint32 BE)               |
+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+
|   Size (cont) |          JPEG Payload (Size bytes)            |
+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+
```

### Client → Server Commands (`recv(5)`)
| `FrameType` | Header Bytes (5 B) | Behavior |
|---|---|---|
| `0x46` (`'F'`) | `['F', _, _, _, _]` | Requests the most recent full-resolution MJPG frame (`GetLastFull()`). Server queues an `'F'` response frame for broadcast to writable clients. |

### Server → Client Frames
| `FrameType` | Trigger | Payload |
|---|---|---|
| `0x54` (`'T'`) | Periodic push every `0.1 s` (~10 FPS) whenever at least one client is writable | 1/4-scale, quality-70 JPEG thumbnail |
| `0x46` (`'F'`) | On demand in response to client `'F'` request | Full-resolution raw camera MJPG frame |

---

## 3. Notes for Future `lbb-enhanced` Implementation

If we add camera support after v1:
- We can expose both the native **TCP `:5006`** LightBurn Bridge camera protocol (for LightBurn Desktop integration) *and* standard **HTTP MJPEG / WebRTC** streams for the `lbb-enhanced` Web UI from a single camera capture worker.
- Support both local USB cameras (V4L2 / AVFoundation / MediaFoundation) and remote IP/RTSP/MJPEG shop cameras.
