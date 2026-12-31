from __future__ import annotations

import fcntl
import json
import os
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[2]
SCRIPT = REPO_ROOT / "scripts" / "prune-target.sh"


def touch_with_mtime(path: Path, mtime: float, data: bytes = b"x" * 64) -> Path:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(data)
    os.utime(path, (mtime, mtime))
    return path


def make_build_unit(
    pkg_dir: Path,
    hash_name: str,
    mtime: float,
    fp_jsons: list[str] | dict[str, dict | str],
    out_files: list[str],
    size_bytes: int = 128,
) -> Path:
    unit = pkg_dir / hash_name
    fp_dir = unit / "fingerprint"
    out_dir = unit / "out"
    fp_dir.mkdir(parents=True, exist_ok=True)
    out_dir.mkdir(parents=True, exist_ok=True)
    payload = b"a" * size_bytes
    if isinstance(fp_jsons, dict):
        for jf, content in fp_jsons.items():
            raw = content.encode("utf-8") if isinstance(content, str) else json.dumps(content).encode("utf-8")
            touch_with_mtime(fp_dir / jf, mtime, raw)
    else:
        for jf in fp_jsons:
            touch_with_mtime(fp_dir / jf, mtime, b"{}")
    if fp_jsons:
        touch_with_mtime(fp_dir / "invoked.timestamp", mtime, b"1")
    for of in out_files:
        touch_with_mtime(out_dir / of, mtime, payload)
    os.utime(unit, (mtime, mtime))
    return unit


def run_prune(*args: str, env: dict[str, str] | None = None) -> subprocess.CompletedProcess[str]:
    merged_env = os.environ.copy()
    if env:
        merged_env.update(env)
    return subprocess.run(
        [str(SCRIPT), *args],
        capture_output=True,
        text=True,
        env=merged_env,
        check=False,
    )


class PruneTargetTest(unittest.TestCase):
    def test_new_build_layout_preserves_distinct_targets_and_prunes_old_hashes(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            target = Path(tmp) / "target"
            pkg = target / "debug" / "build" / "demo-pkg"

            # 1) bin: 旧 + 新
            bin_old = make_build_unit(
                pkg, "1111111111111111", 100, ["bin-demo.json"], ["demo", "demo.d"]
            )
            bin_new = make_build_unit(
                pkg, "2222222222222222", 200, ["bin-demo.json"], ["demo", "demo.d"]
            )
            # 2) test-lib: 单份
            test_lib = make_build_unit(
                pkg,
                "3333333333333333",
                120,
                ["test-lib-demo.json"],
                ["demo-3333333333333333", "demo-3333333333333333.d", "demo.0.rcgu.o"],
            )
            # 3) test-integration-test: 旧 + 新
            it_old = make_build_unit(
                pkg,
                "4444444444444444",
                110,
                ["test-integration-test-it.json"],
                ["it-4444444444444444", "it-4444444444444444.d"],
            )
            it_new = make_build_unit(
                pkg,
                "5555555555555555",
                210,
                ["test-integration-test-it.json"],
                ["it-5555555555555555", "it-5555555555555555.d"],
            )
            # 4) build-script: 单份
            bs = make_build_unit(
                pkg,
                "6666666666666666",
                90,
                ["build-script-build-script-build.json"],
                ["build_script_build", "build_script_build.d"],
            )
            # 5) clippy/check rmeta-only for bin-demo: 旧 + 新（不得与 bin 互相顶掉）
            rmeta_old = make_build_unit(
                pkg,
                "7777777777777777",
                150,
                ["bin-demo.json"],
                ["libdemo-7777777777777777.rmeta", "demo-7777777777777777.d"],
            )
            rmeta_new = make_build_unit(
                pkg,
                "8888888888888888",
                250,
                ["bin-demo.json"],
                ["libdemo-8888888888888888.rmeta", "demo-8888888888888888.d"],
            )
            # 6) 无 fingerprint/*.json 回退逻辑（按 out/ 去 hash 与排除 .rcgu.o）
            fb_old = make_build_unit(
                pkg,
                "9999999999999999",
                80,
                [],
                ["libfb-9999999999999999.rlib", "fb-9999999999999999.a.rcgu.o"],
            )
            fb_new = make_build_unit(
                pkg,
                "aaaaaaaaaaaaaaaa",
                180,
                [],
                ["libfb-aaaaaaaaaaaaaaaa.rlib", "fb-aaaaaaaaaaaaaaaa.b.rcgu.o"],
            )

            res = run_prune("--target-dir", str(target))
            self.assertEqual(res.returncode, 0, res.stderr)

            self.assertFalse(bin_old.exists())
            self.assertTrue(bin_new.exists())
            self.assertTrue(test_lib.exists())
            self.assertFalse(it_old.exists())
            self.assertTrue(it_new.exists())
            self.assertTrue(bs.exists())
            self.assertFalse(rmeta_old.exists())
            self.assertTrue(rmeta_new.exists())
            self.assertFalse(fb_old.exists())
            self.assertTrue(fb_new.exists())

    def test_legacy_deps_layout_and_companion_cleanup(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            target = Path(tmp) / "target"
            deps = target / "debug" / "deps"
            deps.mkdir(parents=True)

            # rlib 旧 + 新（含 .rmeta / .d）
            touch_with_mtime(deps / "libalpha-1111111111111111.rlib", 100)
            touch_with_mtime(deps / "libalpha-1111111111111111.rmeta", 100)
            touch_with_mtime(deps / "alpha-1111111111111111.d", 100)

            touch_with_mtime(deps / "libalpha-2222222222222222.rlib", 200)
            touch_with_mtime(deps / "libalpha-2222222222222222.rmeta", 200)
            touch_with_mtime(deps / "alpha-2222222222222222.d", 200)

            # clippy rmeta-only 不与 rlib 冲突
            touch_with_mtime(deps / "libalpha-3333333333333333.rmeta", 150)
            touch_with_mtime(deps / "alpha-3333333333333333.d", 150)

            # 可执行文件 + .d + .dSYM
            touch_with_mtime(deps / "alpha-4444444444444444", 100)
            touch_with_mtime(deps / "alpha-4444444444444444.d", 100)
            old_dsym = deps / "alpha-4444444444444444.dSYM"
            touch_with_mtime(old_dsym / "Contents" / "Info.plist", 100)
            os.utime(old_dsym, (100, 100))

            touch_with_mtime(deps / "alpha-5555555555555555", 200)
            touch_with_mtime(deps / "alpha-5555555555555555.d", 200)
            new_dsym = deps / "alpha-5555555555555555.dSYM"
            touch_with_mtime(new_dsym / "Contents" / "Info.plist", 200)
            os.utime(new_dsym, (200, 200))

            # 非 hash 文件不受影响
            unhashed = touch_with_mtime(deps / "README.txt", 10)

            res = run_prune("--target-dir", str(target))
            self.assertEqual(res.returncode, 0, res.stderr)

            self.assertFalse((deps / "libalpha-1111111111111111.rlib").exists())
            self.assertFalse((deps / "libalpha-1111111111111111.rmeta").exists())
            self.assertFalse((deps / "alpha-1111111111111111.d").exists())

            self.assertTrue((deps / "libalpha-2222222222222222.rlib").exists())
            self.assertTrue((deps / "libalpha-2222222222222222.rmeta").exists())
            self.assertTrue((deps / "alpha-2222222222222222.d").exists())

            self.assertTrue((deps / "libalpha-3333333333333333.rmeta").exists())
            self.assertTrue((deps / "alpha-3333333333333333.d").exists())

            self.assertFalse((deps / "alpha-4444444444444444").exists())
            self.assertFalse((deps / "alpha-4444444444444444.d").exists())
            self.assertFalse(old_dsym.exists())

            self.assertTrue((deps / "alpha-5555555555555555").exists())
            self.assertTrue((deps / "alpha-5555555555555555.d").exists())
            self.assertTrue(new_dsym.exists())
            self.assertTrue(unhashed.exists())

    def test_incremental_old_dirs_and_sessions_and_lock_skip(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            target = Path(tmp) / "target"
            inc = target / "debug" / "incremental"

            old_dir = inc / "my_crate-111aaa"
            old_s = old_dir / "s-old-1-abc"
            touch_with_mtime(old_s / "query-cache.bin", 100)
            touch_with_mtime(old_dir / "s-old-1.lock", 100)
            os.utime(old_s, (100, 100))
            os.utime(old_dir, (100, 100))

            new_dir = inc / "my_crate-222bbb"
            s_oldest = new_dir / "s-001-a-xyz"
            s_locked = new_dir / "s-002-b-xyz"
            s_newest = new_dir / "s-003-c-xyz"

            touch_with_mtime(s_oldest / "query-cache.bin", 150)
            touch_with_mtime(new_dir / "s-001-a.lock", 150)
            os.utime(s_oldest, (150, 150))

            touch_with_mtime(s_locked / "query-cache.bin", 180)
            locked_file = touch_with_mtime(new_dir / "s-002-b.lock", 180)
            os.utime(s_locked, (180, 180))

            touch_with_mtime(s_newest / "query-cache.bin", 250)
            touch_with_mtime(new_dir / "s-003-c.lock", 250)
            os.utime(s_newest, (250, 250))
            os.utime(new_dir, (250, 250))

            with open(locked_file, "rb") as fh:
                fcntl.flock(fh.fileno(), fcntl.LOCK_EX | fcntl.LOCK_NB)
                try:
                    res = run_prune("--target-dir", str(target))
                finally:
                    fcntl.flock(fh.fileno(), fcntl.LOCK_UN)

            self.assertEqual(res.returncode, 0, res.stderr)
            self.assertFalse(old_dir.exists())
            self.assertTrue(new_dir.exists())
            self.assertFalse(s_oldest.exists())
            self.assertTrue(s_locked.exists())
            self.assertTrue(s_newest.exists())
            self.assertFalse((new_dir / "s-001-a.lock").exists())

    def test_dry_run_keep_two_and_missing_target_and_profile(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            target = Path(tmp) / "target"
            pkg_dbg = target / "debug" / "build" / "pkg"
            pkg_rel = target / "release" / "build" / "pkg"

            h1 = make_build_unit(pkg_dbg, "1111111111111111", 100, ["lib-pkg.json"], ["libpkg.rlib"])
            h2 = make_build_unit(pkg_dbg, "2222222222222222", 200, ["lib-pkg.json"], ["libpkg.rlib"])
            h3 = make_build_unit(pkg_dbg, "3333333333333333", 300, ["lib-pkg.json"], ["libpkg.rlib"])

            r1 = make_build_unit(pkg_rel, "4444444444444444", 100, ["lib-pkg.json"], ["libpkg.rlib"])
            r2 = make_build_unit(pkg_rel, "5555555555555555", 200, ["lib-pkg.json"], ["libpkg.rlib"])

            # --dry-run 不删除任何文件
            dry = run_prune("--target-dir", str(target), "--dry-run")
            self.assertEqual(dry.returncode, 0, dry.stderr)
            self.assertTrue(h1.exists() and h2.exists() and h3.exists())
            self.assertIn("[dry-run]", dry.stdout)

            # --keep 2 保留最新 2 份，且默认 debug 不影响 release
            keep2 = run_prune("--target-dir", str(target), "--keep", "2")
            self.assertEqual(keep2.returncode, 0, keep2.stderr)
            self.assertFalse(h1.exists())
            self.assertTrue(h2.exists() and h3.exists())
            self.assertTrue(r1.exists() and r2.exists())

            # --profile all 修剪 release
            all_res = run_prune("--target-dir", str(target), "--profile", "all")
            self.assertEqual(all_res.returncode, 0, all_res.stderr)
            self.assertFalse(h2.exists())
            self.assertTrue(h3.exists())
            self.assertFalse(r1.exists())
            self.assertTrue(r2.exists())

            # 不存在的目录安全退出 0
            missing = run_prune("--target-dir", str(Path(tmp) / "does-not-exist"))
            self.assertEqual(missing.returncode, 0, missing.stderr)

            # 再次 --quiet 无待清理项时静默
            quiet_noop = run_prune("--target-dir", str(target), "--quiet")
            self.assertEqual(quiet_noop.returncode, 0, quiet_noop.stderr)
            self.assertEqual(quiet_noop.stdout, "")

    def test_build_layout_separates_versions_compile_kind_and_run_build_script(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            target = Path(tmp) / "target"
            pkg = target / "debug" / "build" / "getrandom"

            # v0.3: 旧 profile + 新 profile（同一 path/target/compile_kind）
            v03_old = make_build_unit(
                pkg,
                "1000000000000001",
                100,
                {
                    "lib-getrandom.json": {
                        "path": 1001,
                        "target": 2001,
                        "compile_kind": 0,
                        "profile": 1,
                        "deps": [[9001, "build_script_build", False, 111]],
                    }
                },
                ["libgetrandom-1000000000000001.rlib", "libgetrandom-1000000000000001.rmeta"],
            )
            v03_new = make_build_unit(
                pkg,
                "1000000000000002",
                200,
                {
                    "lib-getrandom.json": {
                        "path": 1001,
                        "target": 2001,
                        "compile_kind": 0,
                        "profile": 2,
                        "deps": [[9001, "build_script_build", False, 222]],
                    }
                },
                ["libgetrandom-1000000000000002.rlib", "libgetrandom-1000000000000002.rmeta"],
            )
            # v0.4: 不同 path/target，必须保留
            v04 = make_build_unit(
                pkg,
                "2000000000000001",
                150,
                {
                    "lib-getrandom.json": {
                        "path": 1002,
                        "target": 2002,
                        "compile_kind": 0,
                        "profile": 2,
                        "deps": [[9002, "build_script_build", False, 333]],
                    }
                },
                ["libgetrandom-2000000000000001.rlib", "libgetrandom-2000000000000001.rmeta"],
            )
            # v0.4 另一个 compile_kind（如 host vs cross），必须保留
            v04_cross = make_build_unit(
                pkg,
                "2000000000000002",
                140,
                {
                    "lib-getrandom.json": {
                        "path": 1002,
                        "target": 2002,
                        "compile_kind": 1,
                        "profile": 2,
                        "deps": [[9002, "build_script_build", False, 333]],
                    }
                },
                ["libgetrandom-2000000000000002.rlib", "libgetrandom-2000000000000002.rmeta"],
            )
            # 对应的两个版本 build-script 编译单元（M = 2）
            bs_v03 = make_build_unit(
                pkg,
                "2500000000000001",
                200,
                {
                    "build-script-build-script-build.json": {
                        "path": 1101,
                        "target": 2101,
                        "compile_kind": 0,
                        "profile": 2,
                        "deps": [],
                    }
                },
                ["build_script_build"],
            )
            bs_v04 = make_build_unit(
                pkg,
                "2500000000000002",
                150,
                {
                    "build-script-build-script-build.json": {
                        "path": 1102,
                        "target": 2102,
                        "compile_kind": 0,
                        "profile": 2,
                        "deps": [],
                    }
                },
                ["build_script_build"],
            )
            # 多版本 run-build-script：v0.3 旧 + 新（同 dep0/dep3），v0.4 单份（不同 dep3）
            rbs_v03_old = make_build_unit(
                pkg,
                "3000000000000001",
                100,
                {
                    "run-build-script-build-script-build.json": {
                        "path": 0,
                        "target": 0,
                        "compile_kind": 0,
                        "profile": 0,
                        "deps": [[9001, "build_script_build", False, 111]],
                    }
                },
                ["out.txt"],
            )
            rbs_v03_new = make_build_unit(
                pkg,
                "3000000000000002",
                210,
                {
                    "run-build-script-build-script-build.json": {
                        "path": 0,
                        "target": 0,
                        "compile_kind": 0,
                        "profile": 0,
                        "deps": [[9001, "build_script_build", False, 111]],
                    }
                },
                ["out.txt"],
            )
            rbs_v04 = make_build_unit(
                pkg,
                "4000000000000001",
                160,
                {
                    "run-build-script-build-script-build.json": {
                        "path": 0,
                        "target": 0,
                        "compile_kind": 0,
                        "profile": 0,
                        "deps": [[9001, "build_script_build", False, 333]],
                    }
                },
                ["out.txt"],
            )
            # 损坏 JSON 安全回退不崩溃
            broken_old = make_build_unit(
                pkg,
                "5000000000000001",
                90,
                {"lib-broken.json": "{not-valid-json"},
                ["libbroken-5000000000000001.rlib"],
            )
            broken_new = make_build_unit(
                pkg,
                "5000000000000002",
                190,
                {"lib-broken.json": "{not-valid-json"},
                ["libbroken-5000000000000002.rlib"],
            )

            res = run_prune("--target-dir", str(target))
            self.assertEqual(res.returncode, 0, res.stderr)

            self.assertFalse(v03_old.exists())
            self.assertTrue(v03_new.exists())
            self.assertTrue(v04.exists())
            self.assertTrue(v04_cross.exists())
            self.assertTrue(bs_v03.exists())
            self.assertTrue(bs_v04.exists())
            self.assertFalse(rbs_v03_old.exists())
            self.assertTrue(rbs_v03_new.exists())
            self.assertTrue(rbs_v04.exists())
            self.assertFalse(broken_old.exists())
            self.assertTrue(broken_new.exists())

    def test_cli_missing_option_values_do_not_swallow_flags(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            target = Path(tmp) / "target"
            pkg = target / "debug" / "build" / "demo"
            h_old = make_build_unit(pkg, "1111111111111111", 100, ["lib-demo.json"], ["libdemo.rlib"])
            h_new = make_build_unit(pkg, "2222222222222222", 200, ["lib-demo.json"], ["libdemo.rlib"])

            cases = [
                ["--target-dir", str(target), "--target-dir", "--dry-run"],
                ["--target-dir", str(target), "--profile", "--dry-run"],
                ["--target-dir", str(target), "--keep", "--dry-run"],
                ["--target-dir=--dry-run"],
                ["--profile=-debug"],
                ["--keep=-1"],
            ]
            for argv in cases:
                with self.subTest(argv=argv):
                    res = run_prune(*argv)
                    self.assertEqual(res.returncode, 2, f"argv={argv} stdout={res.stdout} stderr={res.stderr}")
                    self.assertTrue(h_old.exists() and h_new.exists())

    def test_deps_lib_prefixed_crate_companions_stay_with_primary(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            target = Path(tmp) / "target"
            deps = target / "debug" / "deps"
            deps.mkdir(parents=True)

            # 旧 hash 的 libc 及其伴生文件应一起删除
            old_files = [
                touch_with_mtime(deps / "liblibc-1111111111111111.rlib", 100),
                touch_with_mtime(deps / "libc-1111111111111111.d", 100),
                touch_with_mtime(deps / "libc-1111111111111111.pdb", 100),
                touch_with_mtime(deps / "libc-1111111111111111.libc.cgu0.rcgu.o", 100),
            ]
            # 新 hash 的 libc 及其伴生文件必须全部保留（不得误判为 companion-only）
            new_files = [
                touch_with_mtime(deps / "liblibc-2222222222222222.rlib", 200),
                touch_with_mtime(deps / "libc-2222222222222222.d", 200),
                touch_with_mtime(deps / "libc-2222222222222222.pdb", 200),
                touch_with_mtime(deps / "libc-2222222222222222.libc.cgu0.rcgu.o", 200),
            ]

            res = run_prune("--target-dir", str(target))
            self.assertEqual(res.returncode, 0, res.stderr)

            for f in old_files:
                self.assertFalse(f.exists(), f"old file should be deleted: {f}")
            for f in new_files:
                self.assertTrue(f.exists(), f"new file should be preserved: {f}")

    def test_multiversion_build_rs_same_dep0_and_incremental_slots(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            target = Path(tmp) / "target"
            pkg = target / "debug" / "build" / "shared"
            inc = target / "debug" / "incremental"

            # 两个同名不同版本依赖（v1/v2），均有 build.rs 与实际编译产物
            v1_lib_old = make_build_unit(
                pkg,
                "1000000000000001",
                100,
                {
                    "lib-shared.json": {
                        "path": 1001,
                        "target": 2001,
                        "compile_kind": 0,
                        "profile": 1,
                        "deps": [[7777, "build_script_build", False, 1111]],
                    }
                },
                ["libshared-1000000000000001.rlib", "libshared-1000000000000001.rmeta"],
            )
            v1_lib_new = make_build_unit(
                pkg,
                "1000000000000002",
                200,
                {
                    "lib-shared.json": {
                        "path": 1001,
                        "target": 2001,
                        "compile_kind": 0,
                        "profile": 2,
                        "deps": [[7777, "build_script_build", False, 1111]],
                    }
                },
                ["libshared-1000000000000002.rlib", "libshared-1000000000000002.rmeta"],
            )
            v2_lib = make_build_unit(
                pkg,
                "2000000000000001",
                180,
                {
                    "lib-shared.json": {
                        "path": 1002,
                        "target": 2002,
                        "compile_kind": 0,
                        "profile": 2,
                        "deps": [[7777, "build_script_build", False, 2222]],
                    }
                },
                ["libshared-2000000000000001.rlib", "libshared-2000000000000001.rmeta"],
            )
            # 两个版本的 build-script 编译单元（M = 2）
            bs_v1 = make_build_unit(
                pkg,
                "3000000000000001",
                200,
                {
                    "build-script-build-script-build.json": {
                        "path": 1101,
                        "target": 2101,
                        "compile_kind": 0,
                        "profile": 2,
                        "deps": [],
                    }
                },
                ["build_script_build"],
            )
            bs_v2 = make_build_unit(
                pkg,
                "3000000000000002",
                180,
                {
                    "build-script-build-script-build.json": {
                        "path": 1102,
                        "target": 2102,
                        "compile_kind": 0,
                        "profile": 2,
                        "deps": [],
                    }
                },
                ["build_script_build"],
            )
            # 三个 run-build-script：dep[0] 完全相同（7777），仅 dep[3] 不同；
            # 最旧的废弃 dep3=999 超过 M * keep = 2 份上限，应被清理。
            rbs_obsolete = make_build_unit(
                pkg,
                "4000000000000000",
                90,
                {
                    "run-build-script-build-script-build.json": {
                        "path": 0,
                        "target": 0,
                        "compile_kind": 0,
                        "profile": 0,
                        "deps": [[7777, "build_script_build", False, 999]],
                    }
                },
                ["out.txt"],
            )
            rbs_v1 = make_build_unit(
                pkg,
                "4000000000000001",
                210,
                {
                    "run-build-script-build-script-build.json": {
                        "path": 0,
                        "target": 0,
                        "compile_kind": 0,
                        "profile": 0,
                        "deps": [[7777, "build_script_build", False, 1111]],
                    }
                },
                ["out.txt"],
            )
            rbs_v2 = make_build_unit(
                pkg,
                "4000000000000002",
                190,
                {
                    "run-build-script-build-script-build.json": {
                        "path": 0,
                        "target": 0,
                        "compile_kind": 0,
                        "profile": 0,
                        "deps": [[7777, "build_script_build", False, 2222]],
                    }
                },
                ["out.txt"],
            )
            # 仅 rmeta 的单元不应增加 incremental 活跃槽位
            v1_rmeta = make_build_unit(
                pkg,
                "5000000000000001",
                220,
                {
                    "lib-shared.json": {
                        "path": 1001,
                        "target": 2001,
                        "compile_kind": 0,
                        "profile": 3,
                        "deps": [],
                    }
                },
                ["libshared-5000000000000001.rmeta"],
            )

            # incremental 目录：shared 有 2 个活跃槽位，build_script_build 有 2 个活跃槽位
            inc_shared_stale = inc / "shared-000old"
            inc_shared_v1 = inc / "shared-111v1"
            inc_shared_v2 = inc / "shared-222v2"
            for d, mt in ((inc_shared_stale, 50), (inc_shared_v1, 200), (inc_shared_v2, 180)):
                touch_with_mtime(d / "s-a-1-x" / "query-cache.bin", mt)
                os.utime(d / "s-a-1-x", (mt, mt))
                os.utime(d, (mt, mt))

            inc_bs_v1 = inc / "build_script_build-111v1"
            inc_bs_v2 = inc / "build_script_build-222v2"
            for d, mt in ((inc_bs_v1, 200), (inc_bs_v2, 180)):
                touch_with_mtime(d / "s-b-1-x" / "query-cache.bin", mt)
                os.utime(d / "s-b-1-x", (mt, mt))
                os.utime(d, (mt, mt))

            res = run_prune("--target-dir", str(target))
            self.assertEqual(res.returncode, 0, res.stderr)

            self.assertFalse(v1_lib_old.exists())
            self.assertTrue(v1_lib_new.exists())
            self.assertTrue(v2_lib.exists())
            self.assertTrue(v1_rmeta.exists())
            self.assertTrue(bs_v1.exists())
            self.assertTrue(bs_v2.exists())
            self.assertFalse(rbs_obsolete.exists())
            self.assertTrue(rbs_v1.exists())
            self.assertTrue(rbs_v2.exists())

            self.assertFalse(inc_shared_stale.exists())
            self.assertTrue(inc_shared_v1.exists())
            self.assertTrue(inc_shared_v2.exists())
            self.assertTrue(inc_bs_v1.exists())
            self.assertTrue(inc_bs_v2.exists())

    def test_real_cargo_multiversion_build_rs_zero_rebuild(self) -> None:
        cargo = shutil.which("cargo")
        if cargo is None:
            candidate = Path.home() / ".cargo" / "bin" / "cargo"
            if candidate.is_file():
                cargo = str(candidate)
        if cargo is None:
            self.skipTest("本机未找到 cargo，跳过真实 Cargo 集成测试")

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            shared_v1 = root / "shared_v1"
            shared_v2 = root / "shared_v2"
            demo = root / "demo"
            target_dir = root / "target"

            for pkg_dir, ver, val in (
                (shared_v1, "1.0.0", 1),
                (shared_v2, "2.0.0", 2),
            ):
                (pkg_dir / "src").mkdir(parents=True)
                (pkg_dir / "Cargo.toml").write_text(
                    f'[package]\nname = "shared"\nversion = "{ver}"\nedition = "2021"\n',
                    encoding="utf-8",
                )
                (pkg_dir / "build.rs").write_text(
                    'fn main() {\n    println!("cargo:rerun-if-changed=build.rs");\n'
                    f'    println!("cargo:rustc-env=SHARED_VAL={val}");\n}}\n',
                    encoding="utf-8",
                )
                (pkg_dir / "src" / "lib.rs").write_text(
                    'pub fn value() -> u32 {\n    env!("SHARED_VAL").parse().unwrap()\n}\n',
                    encoding="utf-8",
                )

            (demo / "src").mkdir(parents=True)
            (demo / "Cargo.toml").write_text(
                '[package]\nname = "demo"\nversion = "0.1.0"\nedition = "2021"\n\n'
                '[dependencies]\n'
                'shared_v1 = { package = "shared", path = "../shared_v1" }\n'
                'shared_v2 = { package = "shared", path = "../shared_v2" }\n',
                encoding="utf-8",
            )
            (demo / "src" / "main.rs").write_text(
                'fn main() {\n    assert_eq!(shared_v1::value() + shared_v2::value(), 3);\n}\n',
                encoding="utf-8",
            )

            build_cmd = [
                cargo,
                "build",
                "--offline",
                "--manifest-path",
                str(demo / "Cargo.toml"),
                "--target-dir",
                str(target_dir),
            ]
            first = subprocess.run(build_cmd, capture_output=True, text=True, check=False)
            self.assertEqual(first.returncode, 0, first.stderr)

            pruned = run_prune("--target-dir", str(target_dir))
            self.assertEqual(pruned.returncode, 0, pruned.stderr)

            second = subprocess.run(
                [*build_cmd, "--message-format=json"],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(second.returncode, 0, second.stderr)
            self.assertNotIn("Compiling ", second.stderr)
            artifacts = []
            for line in second.stdout.splitlines():
                msg = json.loads(line)
                if msg.get("reason") == "compiler-artifact":
                    artifacts.append(msg)
                    self.assertTrue(
                        msg.get("fresh") is True,
                        f"Expected fresh artifact after prune, got: {msg}",
                    )
            self.assertGreaterEqual(len(artifacts), 3)


if __name__ == "__main__":
    unittest.main()
