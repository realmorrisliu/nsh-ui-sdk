import hashlib
import io
import json
import tarfile
import unittest
from pathlib import Path
from unittest.mock import patch

import release


class ReleaseTests(unittest.TestCase):
    def test_tag_matches_workspace(self):
        version = json.loads(Path("nsh.json").read_text())["version"]
        self.assertEqual(release.check_versions(f"v{version}"), version)
        for tag in (version, f"v{version}-rc.1", "v99.99.99"):
            with self.subTest(tag=tag), self.assertRaises(SystemExit):
                release.check_versions(tag)

    def test_existing_version_must_match_source(self):
        data = io.BytesIO()
        with tarfile.open(fileobj=data, mode="w:gz") as archive:
            info = tarfile.TarInfo("nsh-ui-sdk-1.0.0/.cargo_vcs_info.json")
            content = b'{"git":{"sha1":"original"}}'
            info.size = len(content)
            archive.addfile(info, io.BytesIO(content))
        body = data.getvalue()
        entry = {"vers": "1.0.0", "cksum": hashlib.sha256(body).hexdigest(), "yanked": False}
        for sha, yanked in [("original", False), ("different", False), ("original", True)]:
            entry["yanked"] = yanked
            with self.subTest(sha=sha, yanked=yanked), patch.object(
                release, "fetch", side_effect=[json.dumps(entry).encode(), body]
            ):
                if sha == "original" and not yanked:
                    self.assertTrue(release.published("nsh-ui-sdk", "1.0.0", sha))
                else:
                    with self.assertRaises(SystemExit):
                        release.published("nsh-ui-sdk", "1.0.0", sha)

    @patch("release.subprocess.check_output", return_value="original")
    @patch("release.subprocess.run")
    def test_resume_only_missing_crates(self, run, _head):
        def published(name, version, sha):
            return name != "nsh-ui-sdk" or run.called

        with patch.object(release, "published", side_effect=published):
            release.publish("1.0.0")
            release.publish("1.0.0")
        run.assert_called_once()
        args = run.call_args.args[0]
        self.assertEqual(set(args) & release.CRATES, {"nsh-ui-sdk"})


if __name__ == "__main__":
    unittest.main()
