"""Checks that tour.py shards cover every tour exactly once and stay balanced."""
import pathlib
import subprocess
import sys
import tempfile
import unittest

HERE = pathlib.Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import tour  # noqa: E402


class TourShardingTest(unittest.TestCase):
    def test_real_tours_partition_exactly_for_many_shard_counts(self):
        all_tours = sorted((HERE / "tours").glob("*.txt"))
        self.assertGreater(len(all_tours), 0)
        for total in (1, 2, 3, 4, 5, 7, len(all_tours), len(all_tours) + 2):
            seen = []
            for idx in range(1, total + 1):
                shard = tour.select_shard(all_tours, idx, total)
                seen.extend(shard)
            self.assertEqual(len(seen), len(all_tours), f"total={total}")
            self.assertEqual(set(seen), set(all_tours), f"total={total}")

    def test_added_tours_are_included_exactly_once(self):
        with tempfile.TemporaryDirectory() as d:
            root = pathlib.Path(d)
            specs = {
                "alpha": "wait 300\nwait 1000\n",
                "beta": "wait 9000\ncheck a\n",
                "gamma": "wait 9000\ncheck b\n",
                "delta": "wait 60\n",
                "epsilon": "# comment\nuntil-playing 4\n",
            }
            files = []
            for name, body in specs.items():
                p = root / f"{name}.txt"
                p.write_text(body, encoding="utf-8")
                files.append(p)
            # Add a new tour later and verify every shard count still partitions cleanly.
            extra = root / "zeta_new.txt"
            extra.write_text("wait 4500\npress Login\n", encoding="utf-8")
            files.append(extra)
            for total in (2, 3, 4):
                seen = [t for i in range(1, total + 1) for t in tour.select_shard(files, i, total)]
                self.assertEqual(len(seen), len(files))
                self.assertEqual(set(seen), set(files))

    def test_three_shards_are_time_balanced(self):
        all_tours = sorted((HERE / "tours").glob("*.txt"))
        loads = [sum(tour.tour_weight(t) for t in tour.select_shard(all_tours, i, 3)) for i in (1, 2, 3)]
        self.assertLessEqual(max(loads) - min(loads), 15_000, f"unbalanced shard loads: {loads}")

    def test_cli_list_shards_match_full_list(self):
        run = lambda *args: subprocess.run(
            [sys.executable, str(HERE / "tour.py"), "--list", *args],
            check=True, capture_output=True, text=True,
        ).stdout.splitlines()
        full = run()
        sharded = [name for i in (1, 2, 3) for name in run("--shard", f"{i}/3")]
        self.assertEqual(len(sharded), len(full))
        self.assertEqual(set(sharded), set(full))

    def test_invalid_shard_specs_fail(self):
        for bad in ("0/3", "4/3", "1/0", "-1/3", "abc", "1/2/3", "1/"):
            with self.assertRaises(ValueError, msg=bad):
                tour.parse_shard(bad)
        r = subprocess.run(
            [sys.executable, str(HERE / "tour.py"), "--list", "--only", "code", "--shard", "1/3"],
            capture_output=True, text=True,
        )
        self.assertNotEqual(r.returncode, 0)


if __name__ == "__main__":
    unittest.main()
