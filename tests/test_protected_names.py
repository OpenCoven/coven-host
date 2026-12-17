"""Run against a candidate CLI and an unfiltered legacy CLI in disposable profiles."""
from contextlib import contextmanager
from hashlib import sha256
import json
from pathlib import Path
import subprocess
import sys
import tempfile

from installed_deletion import stop, until, write_token
from test_multi_client import Client, rows


def digest_tree(root):
    return {p.relative_to(root).as_posix(): sha256(p.read_bytes()).hexdigest()
            for p in sorted(root.rglob("*")) if p.is_file()}


@contextmanager
def network(work, server, binaries):
    key = work / "key"
    write_token(key)
    clients = [Client(binary, work / str(i), False) for i, binary in enumerate(binaries)]
    log = work / "server.log"
    with log.open("w") as out:
        peer = subprocess.Popen([server, "host", "serve", "--storage", work / "peer",
                                 "--port", "0", "--token-file", key], stdout=out, env=clients[0].env)
    started = []
    try:
        until(lambda: peer.poll() is not None or "Serving Castle demo on " in log.read_text())
        assert peer.poll() is None, log.read_text()
        port = int(log.read_text().splitlines()[0].rsplit(":", 1)[1])
        for client in clients:
            client.run("init", "--root", client.root)
            started.append(client)
            client.run("connect", f"http://127.0.0.1:{port}", "--token-file", key)
        yield clients
    finally:
        stop(peer)
        for client in started:
            client.disconnect()


def incoming(work, candidate, legacy, name, deleted, exists):
    with network(work, legacy, [legacy, candidate]) as (writer, reader):
        root = reader.file.parent
        victim = root / "deep" / name
        source = writer.file.parent / "deep" / name
        source.parent.mkdir()
        source.write_bytes(b"legacy peer")
        writer.file.write_bytes(b"ordinary")
        (writer.file.parent / "aaa.md").write_bytes(b"sorts before")
        writer.run("sync")
        if deleted:
            source.unlink()
            writer.run("sync")
        victim.parent.mkdir()
        if exists:
            victim.write_bytes(b"local protected")
        database = reader.state / "client.sqlite"
        peer_db = work / "peer/host.sqlite"
        peer_before = rows(peer_db, "SELECT path,revision FROM files ORDER BY path")
        path = "files/deep/" + name
        if deleted:
            assert rows(peer_db, "SELECT revision FROM deleted_versions WHERE path=?", path) == [(2,)]
            assert all(key != path for key, _ in peer_before)
        else:
            assert (path, 1) in peer_before
        assert ("files/note.md", 1) in peer_before
        before = digest_tree(root)
        result = json.loads(reader.run("sync", success=False))
        after = digest_tree(root)
        print(json.dumps(dict(name=name, deleted=deleted, exists=exists, before=before, after=after, result=result)), flush=True)
        assert before == after
        assert peer_before == rows(peer_db, "SELECT path,revision FROM files ORDER BY path")
        for table in ["baseline", "pending", "pending_delete", "incoming"]:
            assert rows(database, f"SELECT count(*) FROM {table}") == [(0,)]
        assert name in result["error"] and result["phase"] == "needs attention"
        assert result.get("code") == "host_protected_path", result


def outgoing(work, candidate):
    with network(work, candidate, [candidate, candidate]) as (a, b):
        base = a.file.parent
        for depth in range(1, 16):
            folder = base.joinpath(*(["nested"] * (depth - 1)))
            folder.mkdir(parents=True, exist_ok=True)
            for name in ["SOUL.md", "IdEnTiTy.Md", "ward.toml"]:
                (folder / name).write_bytes(b"owner only")
        before = digest_tree(base)
        a.file.write_bytes(b"ordinary")
        a.run("sync")
        b.run("sync")
        assert b.file.read_bytes() == b"ordinary"
        assert len(digest_tree(b.file.parent)) == 1
        assert rows(work / "peer/host.sqlite", "SELECT path FROM files") == [("files/note.md",)]
        a.file.rename(base / "moved.md")
        a.run("sync")
        b.run("sync")
        moved = b.file.parent / "moved.md"
        assert not b.file.exists() and moved.read_bytes() == b"ordinary"
        # A rename to an excluded name removes the old public path. A rename
        # back to an ordinary name makes only that ordinary path visible.
        hidden = moved.parent / "ward.toml"
        moved.rename(hidden)
        b.run("sync")
        a.run("sync")
        assert not (base / "moved.md").exists()
        assert hidden.read_bytes() == b"ordinary"
        assert digest_tree(base) == before
        hidden.rename(moved)
        b.run("sync")
        a.run("sync")
        assert (base / "moved.md").read_bytes() == b"ordinary"
        moved.unlink()
        b.run("sync")
        a.run("sync")
        for name in ["soul.md", "identity.md", "ward.toml"]:
            for choice in [["--local"], ["--remote"], ["--merged", base / "SOUL.md"]]:
                result = subprocess.run([candidate, "host", "resolve", "files/" + name, *choice],
                                        env=a.env, capture_output=True, timeout=60)
                assert result.returncode and b"unsupported Castle path" in result.stderr, result.stderr
        assert digest_tree(base) == before
        print(json.dumps(dict(outgoing=len(before), before=before, after=digest_tree(base))), flush=True)


def conflicts(work, candidate):
    with network(work, candidate, [candidate, candidate]) as (a, b):
        protected = b.file.parent / "SOUL.md"
        protected.write_bytes(b"owner only")
        merged = work / "merged.md"
        merged.write_bytes(b"merged")
        for choice, expected in [(["--local"], b"local"), (["--remote"], b"remote"),
                                 (["--merged", merged], b"merged")]:
            # Each round starts with identical bytes and two independent edits.
            a.file.write_bytes(b"base")
            a.run("sync")
            b.run("sync")
            b.file.write_bytes(b"local")
            a.file.write_bytes(b"remote")
            a.run("sync")
            b.run("sync", success=False)
            assert len(b.status()["conflicts"]) == 1
            b.run("resolve", "files/note.md", *choice)
            b.run("sync")
            a.run("sync")
            assert a.file.read_bytes() == b.file.read_bytes() == expected
            assert not b.status()["conflicts"]
            assert protected.read_bytes() == b"owner only"
            assert not (a.file.parent / protected.name).exists()
            print(json.dumps(dict(resolution=choice[0], after=digest_tree(b.file.parent))), flush=True)


def late_workspace(work, candidate):
    with network(work, candidate, [candidate, candidate]) as (writer, reader):
        roster = Path(reader.env["COVEN_HOME"]) / "familiars.toml"
        roster.write_text("[[familiar]]\nid = 'synthetic'\nworkspace = " +
                          json.dumps(str(reader.file.parent)) + "\n")
        writer.file.write_bytes(b"queued")
        writer.run("sync")
        before = digest_tree(reader.root)
        for args in [["sync"], ["resolve", "files/note.md", "--remote"]]:
            reply = subprocess.run([candidate, "host", *args], env=reader.env, capture_output=True, timeout=60)
            assert reply.returncode and b"host_root_overlaps_workspace" in reply.stderr, reply.stderr
        log = work / "watch.log"
        with log.open("w") as out:
            watcher = subprocess.Popen([candidate, "host", "watch"], stdout=out, env=reader.env)
        try:
            until(lambda: "host_root_overlaps_workspace" in log.read_text() or watcher.poll() is not None)
            assert watcher.poll() is None
            assert any(json.loads(line).get("code") == "host_root_overlaps_workspace"
                       for line in log.read_text().splitlines())
            assert digest_tree(reader.root) == before
            roster.unlink()
            until(lambda: reader.file.exists() and reader.file.read_bytes() == b"queued")
            print(json.dumps(dict(watch="refused then resumed", before=before, after=digest_tree(reader.root))),
                  flush=True)
        finally:
            stop(watcher)


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("Enable Python assertions")
    binary, old = map(lambda arg: Path(arg).resolve(strict=True), sys.argv[1:])
    for filename in ("soul.md", "identity.md", "ward.toml"):
        for tombstone in (False, True):
            for present in (False, True):
                with tempfile.TemporaryDirectory() as tmp:
                    incoming(Path(tmp).resolve(), binary, old, filename, tombstone, present)
    for case in (outgoing, conflicts, late_workspace):
        with tempfile.TemporaryDirectory() as tmp:
            case(Path(tmp).resolve(), binary)
