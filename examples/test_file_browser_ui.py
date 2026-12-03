import socket
import struct
import sys
import time

THINS_PROTO_VER = 1
THINS_HEADER_BYTES = 12
THINS_MAX_TEXT_BYTES = 128
THINS_LIST_ENTRY_NAME_BYTES = 32

# Header flags
THINS_FLAG_ACK_REQ = 1 << 0
THINS_FLAG_IS_REPLY = 1 << 1
THINS_FLAG_EOF = 1 << 3

# Message types
THINS_MSG_SESSION_OPEN = 0x10
THINS_MSG_ACK = 0x15
THINS_MSG_DISPLAY_SET = 0x20
THINS_MSG_ELEM_UPDATE = 0x21
THINS_MSG_UI_EVT = 0x30
THINS_MSG_FILE_OPEN = 0x40
THINS_MSG_FILE_CLOSE = 0x42
THINS_MSG_FILE_READ = 0x45
THINS_MSG_FILE_LIST = 0x49

# Element types, flags, hints & layout
THINS_TYPE_LABEL = 1
THINS_TYPE_BUTTON = 2
THINS_TYPE_DIVIDER = 8

THINS_ELEM_FLAG_READONLY = 1 << 2
THINS_HINT_NEW_ROW = 1
THINS_HINT_FULL_WIDTH = 2
THINS_LAYOUT_AUTO = 0

THINS_ELEM_UPD_TEXT = 1 << 0
THINS_EVT_CLICK = 1
THINS_OPEN_READ = 1 << 0
THINS_ENTRY_FILE = 1
THINS_LIST_RESP_HAS_MORE = 1 << 0


class ProtocolClientError(Exception):
    """Actionable error for UDP transport or wire protocol issues."""


def describe_status(code: int) -> str:
    names = {
        0: "THINS_OK",
        1: "THINS_ERR_BAD_PACKET",
        2: "THINS_ERR_UNSUPPORTED_VER",
        3: "THINS_ERR_UNSUPPORTED_MSG",
        4: "THINS_ERR_UNAPPROVED_IP",
        5: "THINS_ERR_NO_SESSION",
        6: "THINS_ERR_SESSION_BUSY",
        7: "THINS_ERR_QUOTA_EXCEEDED",
        8: "THINS_ERR_BAD_ID",
        9: "THINS_ERR_BAD_HANDLE",
        10: "THINS_ERR_ACCESS_DENIED",
        11: "THINS_ERR_NOT_FOUND",
        12: "THINS_ERR_IO_ERROR",
    }
    label = names.get(code, "UNKNOWN_STATUS")
    return f"{label} ({code})"


def align2(data: bytes) -> bytes:
    if len(data) % 2 == 1:
        return data + b"\x00"
    return data


def pack_u32_words(val: int) -> bytes:
    lo = val & 0xFFFF
    hi = (val >> 16) & 0xFFFF
    return struct.pack("<HH", lo, hi)


def unpack_u32_words(buf: bytes, offset: int) -> tuple[int, int]:
    if offset + 4 > len(buf):
        raise ProtocolClientError(
            f"Truncated u32 word pair at offset {offset} (packet length {len(buf)})"
        )
    lo, hi = struct.unpack_from("<HH", buf, offset)
    return ((hi << 16) | lo), offset + 4


def encode_header(
    msg_type: int,
    flags: int,
    session_id: int,
    seq: int,
    payload: bytes,
    status: int = 0,
) -> bytes:
    return (
        struct.pack(
            "<BBHHHHH",
            THINS_PROTO_VER,
            msg_type,
            flags,
            session_id,
            seq,
            len(payload),
            status,
        )
        + payload
    )


def decode_header(pkt: bytes) -> tuple[dict, bytes]:
    if len(pkt) < THINS_HEADER_BYTES:
        raise ProtocolClientError(
            f"Received short UDP packet ({len(pkt)} bytes); expected at least {THINS_HEADER_BYTES}-byte header"
        )
    ver, msg_type, flags, session_id, seq, payload_len, status = struct.unpack_from(
        "<BBHHHHH", pkt, 0
    )
    if ver != THINS_PROTO_VER:
        raise ProtocolClientError(
            f"Protocol version mismatch: server sent v{ver}, expected v{THINS_PROTO_VER}"
        )
    payload = pkt[THINS_HEADER_BYTES : THINS_HEADER_BYTES + payload_len]
    if len(payload) != payload_len:
        raise ProtocolClientError(
            f"Truncated payload for msg_type=0x{msg_type:02x}: header declared {payload_len} bytes, got {len(payload)}"
        )
    return (
        {
            "version": ver,
            "msg_type": msg_type,
            "flags": flags,
            "session_id": session_id,
            "seq": seq,
            "payload_len": payload_len,
            "status": status,
        },
        payload,
    )


def encode_element_record(
    elem_id: int,
    elem_type: int,
    elem_flags: int,
    layout_hint: int,
    val: int,
    aux0: int,
    aux1: int,
    text: str,
) -> bytes:
    raw_text = text.encode("utf-8")[:THINS_MAX_TEXT_BYTES]
    fixed = (
        struct.pack("<HHHH", elem_id, elem_type, elem_flags, layout_hint)
        + pack_u32_words(val)
        + struct.pack("<HHH", aux0, aux1, len(raw_text))
    )
    return fixed + align2(raw_text)


def send_pkt(
    sock: socket.socket,
    server: tuple[str, int],
    msg_type: int,
    flags: int,
    session_id: int,
    seq: int,
    payload: bytes = b"",
) -> None:
    pkt = encode_header(msg_type, flags, session_id, seq, payload, 0)
    try:
        sock.sendto(pkt, server)
    except OSError as exc:
        raise ProtocolClientError(
            f"Failed to send UDP packet (msg=0x{msg_type:02x}, seq={seq}) to {server[0]}:{server[1]}: {exc}"
        ) from exc


def recv_pkt(
    sock: socket.socket,
    server: tuple[str, int],
    context: str,
    allow_timeout: bool = False,
) -> tuple[dict, bytes] | None:
    try:
        data, _ = sock.recvfrom(2048)
    except TimeoutError as exc:
        if allow_timeout:
            return None
        raise ProtocolClientError(
            f"Timed out waiting for reply from {server[0]}:{server[1]} during {context}. "
            f"Check that thinsrv is running on {server[0]}:{server[1]} and that this client IP is allowed."
        ) from exc
    except OSError as exc:
        raise ProtocolClientError(
            f"UDP receive error from {server[0]}:{server[1]} during {context}: {exc}"
        ) from exc

    hdr, payload = decode_header(data)
    if hdr["msg_type"] == 0x16:  # THINS_MSG_ERROR
        raise ProtocolClientError(
            f"Server returned ERROR reply during {context}: {describe_status(hdr['status'])}"
        )
    return hdr, payload


def read_file_readonly(
    sock: socket.socket,
    server: tuple[str, int],
    session_id: int,
    seq_box: list[int],
    filename: str,
) -> str:
    raw_name = filename.encode("utf-8")
    open_payload = struct.pack("<HH", THINS_OPEN_READ, len(raw_name)) + align2(raw_name)
    send_pkt(sock, server, THINS_MSG_FILE_OPEN, 0, session_id, seq_box[0], open_payload)
    seq_box[0] = (seq_box[0] + 1) & 0xFFFF

    res = recv_pkt(sock, server, f"FILE_OPEN('{filename}')", allow_timeout=False)
    if res is None:
        return f"[Timed out opening '{filename}']"
    ohdr, opayload = res
    if ohdr["status"] != 0:
        return f"[Cannot open '{filename}': {describe_status(ohdr['status'])}]"
    if len(opayload) < 8:
        return f"[Malformed FILE_OPEN response ({len(opayload)} bytes) for '{filename}']"

    handle, _res = struct.unpack_from("<HH", opayload, 0)
    chunks = bytearray()
    offset = 0

    while len(chunks) < THINS_MAX_TEXT_BYTES:
        read_payload = struct.pack("<HH", handle, 128) + pack_u32_words(offset)
        send_pkt(sock, server, THINS_MSG_FILE_READ, 0, session_id, seq_box[0], read_payload)
        seq_box[0] = (seq_box[0] + 1) & 0xFFFF

        r_res = recv_pkt(
            sock,
            server,
            f"FILE_READ('{filename}', handle={handle}, offset={offset})",
            allow_timeout=False,
        )
        if r_res is None:
            return f"[Timed out reading '{filename}' at offset {offset}]"
        rhdr, rpayload = r_res
        if rhdr["status"] != 0:
            return f"[Read error on '{filename}': {describe_status(rhdr['status'])}]"
        if len(rpayload) < 8:
            return f"[Malformed FILE_READ response ({len(rpayload)} bytes) on '{filename}']"

        _h, dlen = struct.unpack_from("<HH", rpayload, 0)
        _off, pos = unpack_u32_words(rpayload, 4)
        if pos + dlen > len(rpayload):
            return f"[Truncated FILE_READ chunk ({dlen} bytes) on '{filename}']"
        chunk = rpayload[pos : pos + dlen]
        chunks.extend(chunk)
        offset += dlen
        if dlen == 0 or (rhdr["flags"] & THINS_FLAG_EOF) != 0:
            break

    close_payload = struct.pack("<H", handle)
    send_pkt(sock, server, THINS_MSG_FILE_CLOSE, 0, session_id, seq_box[0], close_payload)
    seq_box[0] = (seq_box[0] + 1) & 0xFFFF
    close_res = recv_pkt(
        sock, server, f"FILE_CLOSE('{filename}', handle={handle})", allow_timeout=True
    )
    if close_res is not None:
        chdr, _ = close_res
        if chdr["status"] != 0:
            print(f"Warning: FILE_CLOSE for '{filename}' returned {describe_status(chdr['status'])}")

    return bytes(chunks).decode("utf-8", errors="replace")


def parse_server_addr(raw_arg: str | None) -> tuple[str, int]:
    target = raw_arg if raw_arg else "127.0.0.1:9000"
    if ":" not in target:
        raise ProtocolClientError(
            f"Invalid server address '{target}': expected <host>:<port>, e.g. 127.0.0.1:9000"
        )
    host, port_str = target.rsplit(":", 1)
    if not host:
        raise ProtocolClientError(f"Invalid server address '{target}': missing host")
    try:
        port = int(port_str)
    except ValueError as exc:
        raise ProtocolClientError(
            f"Invalid port '{port_str}' in server address '{target}'"
        ) from exc
    if not (1 <= port <= 65535):
        raise ProtocolClientError(f"Port {port} out of range (must be 1..65535)")
    return host, port


def run_client(server: tuple[str, int]) -> None:
    sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    sock.bind(("0.0.0.0", 0))
    sock.settimeout(1.0)

    session_id = 21
    tab_id = 1
    viewer_elem_id = 100
    seq_box = [1]

    title = b"PyFileBrowser"
    open_sess_payload = struct.pack("<HHHH", 0, 800, 600, len(title)) + align2(title)
    send_pkt(sock, server, THINS_MSG_SESSION_OPEN, 0, session_id, seq_box[0], open_sess_payload)
    seq_box[0] += 1

    sess_res = recv_pkt(sock, server, "SESSION_OPEN", allow_timeout=False)
    assert sess_res is not None
    shdr, _ = sess_res
    print(f"SESSION_OPEN status={describe_status(shdr['status'])}")
    if shdr["status"] != 0:
        raise ProtocolClientError(
            f"SESSION_OPEN rejected by server: {describe_status(shdr['status'])}"
        )

    files: list[str] = []
    idx = 0
    while True:
        list_payload = struct.pack("<HHHH", idx, 16, 0, 1) + align2(b".")
        send_pkt(sock, server, THINS_MSG_FILE_LIST, 0, session_id, seq_box[0], list_payload)
        seq_box[0] += 1

        list_res = recv_pkt(sock, server, f"FILE_LIST(start_idx={idx})", allow_timeout=False)
        assert list_res is not None
        lhdr, lpayload = list_res
        if lhdr["status"] != 0:
            raise ProtocolClientError(
                f"FILE_LIST failed at index {idx}: {describe_status(lhdr['status'])}"
            )
        if len(lpayload) < 6:
            raise ProtocolClientError(
                f"Malformed FILE_LIST_RESP payload ({len(lpayload)} bytes; need at least 6)"
            )

        next_idx, entry_count, list_status = struct.unpack_from("<HHH", lpayload, 0)
        pos = 6
        entry_wire_bytes = 8 + THINS_LIST_ENTRY_NAME_BYTES
        for entry_i in range(entry_count):
            if pos + entry_wire_bytes > len(lpayload):
                raise ProtocolClientError(
                    f"Truncated directory entry #{entry_i} in FILE_LIST_RESP at byte {pos}/{len(lpayload)}"
                )
            etype, _attr = struct.unpack_from("<HH", lpayload, pos)
            _size, pos = unpack_u32_words(lpayload, pos + 4)
            raw_name = lpayload[pos : pos + THINS_LIST_ENTRY_NAME_BYTES]
            pos += THINS_LIST_ENTRY_NAME_BYTES
            name = raw_name.split(b"\x00", 1)[0].decode("utf-8", errors="replace")
            if etype == THINS_ENTRY_FILE and name:
                files.append(name)

        idx = next_idx
        if (list_status & THINS_LIST_RESP_HAS_MORE) == 0:
            break

    elem_to_file: dict[int, str] = {}
    records: list[bytes] = []

    records.append(
        encode_element_record(
            200,
            THINS_TYPE_LABEL,
            THINS_ELEM_FLAG_READONLY,
            THINS_HINT_NEW_ROW,
            0,
            0,
            0,
            "Python Client - Files (click to view read-only):",
        )
    )

    next_eid = 1
    for fname in files:
        eid = next_eid
        next_eid += 1
        elem_to_file[eid] = fname
        records.append(
            encode_element_record(
                eid,
                THINS_TYPE_BUTTON,
                0,
                THINS_HINT_NEW_ROW,
                eid,
                0,
                0,
                fname,
            )
        )

    records.append(
        encode_element_record(
            308,
            THINS_TYPE_DIVIDER,
            0,
            THINS_HINT_NEW_ROW,
            0,
            0,
            0,
            "",
        )
    )

    records.append(
        encode_element_record(
            viewer_elem_id,
            THINS_TYPE_LABEL,
            THINS_ELEM_FLAG_READONLY,
            THINS_HINT_FULL_WIDTH,
            0,
            0,
            0,
            "[Select a file button to display read-only contents]",
        )
    )

    disp_payload = (
        struct.pack("<HHHH", tab_id, THINS_LAYOUT_AUTO, 0, len(records))
        + b"".join(records)
    )
    send_pkt(
        sock,
        server,
        THINS_MSG_DISPLAY_SET,
        THINS_FLAG_ACK_REQ,
        session_id,
        seq_box[0],
        disp_payload,
    )
    seq_box[0] += 1
    disp_res = recv_pkt(sock, server, "DISPLAY_SET", allow_timeout=True)
    if disp_res is not None:
        dhdr, _ = disp_res
        if dhdr["status"] != 0:
            raise ProtocolClientError(
                f"DISPLAY_SET rejected by server: {describe_status(dhdr['status'])}"
            )

    print(
        f"Display list sent with {len(elem_to_file)} file buttons. Listening for UI_EVT (Ctrl+C to stop)..."
    )

    while True:
        evt_res = recv_pkt(sock, server, "UI_EVT poll", allow_timeout=True)
        if evt_res is None:
            continue
        hdr, payload = evt_res

        if hdr["msg_type"] == THINS_MSG_UI_EVT:
            if len(payload) < 12:
                print(f"Warning: ignored short UI_EVT payload ({len(payload)} bytes)")
                continue
            if (hdr["flags"] & THINS_FLAG_ACK_REQ) != 0:
                send_pkt(
                    sock,
                    server,
                    THINS_MSG_ACK,
                    THINS_FLAG_IS_REPLY,
                    hdr["session_id"],
                    hdr["seq"],
                    b"",
                )

            ev_tab, ev_elem, ev_type = struct.unpack_from("<HHH", payload, 0)
            _val, pos = unpack_u32_words(payload, 6)
            if pos + 2 > len(payload):
                print("Warning: ignored truncated UI_EVT text length")
                continue
            tlen = struct.unpack_from("<H", payload, pos)[0]
            _ = payload[pos + 2 : pos + 2 + tlen]

            if ev_type == THINS_EVT_CLICK and ev_elem in elem_to_file:
                fname = elem_to_file[ev_elem]
                print(f"Clicked '{fname}' (elem {ev_elem}) -> loading read-only view")
                body = read_file_readonly(sock, server, session_id, seq_box, fname)
                prefix = f"[READ-ONLY: {fname}]\n"
                max_body = max(0, THINS_MAX_TEXT_BYTES - len(prefix.encode("utf-8")))
                view_text = prefix + body[:max_body]
                raw_view = view_text.encode("utf-8")

                upd_payload = (
                    struct.pack("<HHH", ev_tab, viewer_elem_id, THINS_ELEM_UPD_TEXT)
                    + pack_u32_words(0)
                    + struct.pack("<HHH", 0, 0, THINS_ELEM_FLAG_READONLY)
                    + struct.pack("<H", len(raw_view))
                    + align2(raw_view)
                )
                send_pkt(
                    sock,
                    server,
                    THINS_MSG_ELEM_UPDATE,
                    0,
                    session_id,
                    seq_box[0],
                    upd_payload,
                )
                seq_box[0] = (seq_box[0] + 1) & 0xFFFF
                time.sleep(0.01)


def main() -> int:
    try:
        server = parse_server_addr(sys.argv[1] if len(sys.argv) >= 2 else None)
        run_client(server)
        return 0
    except KeyboardInterrupt:
        print("\nStopped by user.")
        return 0
    except ProtocolClientError as exc:
        print(f"Error: {exc}", file=sys.stderr)
        return 1
    except Exception as exc:
        print(f"Unexpected error ({type(exc).__name__}): {exc}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
