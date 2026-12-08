"""Ensure incompatible packages cannot emit a mutating CLI INSTALL."""
from contextlib import nullcontext
from pathlib import Path
import struct
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "tools"))
import nrios


def native(arch=1, abi=1, ident=1, version=1, code=b"abcdefgh",
           entry=0, stack=32, reserved=0, name=b"test", declared=None):
    head = struct.pack("<4sHHIIHHHH16s", b"NRA1", arch, abi, ident, version,
                       len(code) if declared is None else declared, entry, stack, reserved, name)
    head += nrios.crc(code)
    return head + nrios.crc(head) + code


def info(arch=1, abi=1, slots=2, code=2048, stack=2048):
    return nrios.INFO.pack(arch, abi, slots, code, stack, 0, 0, 0)


class InstallPreflight(unittest.TestCase):
    def invoke(self, contents, device_info, mutates=False, connects=True):
        reply = nrios.METADATA.pack(1, 1, 8, 0, 32, b"test")
        with tempfile.TemporaryDirectory() as root:
            file = Path(root) / "app"
            file.write_bytes(contents)
            args = SimpleNamespace(command="install", package=file, timeout=1)
            fd = object()
            with (patch.object(nrios, "connection", return_value=nullcontext(fd)) as connect,
                  patch.object(nrios, "transact", side_effect=[device_info, reply]) as transact):
                if mutates:
                    self.assertEqual(nrios.device_command(args), nrios.metadata(reply))
                else:
                    with self.assertRaises((ValueError, TimeoutError)):
                        nrios.device_command(args)
                self.assertEqual(connect.call_count, int(connects))
                if not connects:
                    transact.assert_not_called()
                else:
                    expected = [(fd, nrios.OPS["info"], b"", 1)]
                    if mutates:
                        expected.append((fd, nrios.OPS["install"], contents, 1))
                    self.assertEqual([call.args for call in transact.call_args_list], expected)
                    self.assertEqual([call.kwargs for call in transact.call_args_list],
                                     [{"sequence": index + 1} for index in range(len(expected))])

    def test_native_and_signed_bytes_pass_unchanged(self):
        for body in (native(), b"NRS2" + bytes(range(64)) + native()):
            self.invoke(body, info(), mutates=True)

    def test_supported_non_c3_architectures(self):
        for arch in (2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 15):
            with self.subTest(arch=arch):
                self.invoke(native(arch=arch, entry=4), info(arch=arch), mutates=True)

    def test_bad_envelope_checksum_and_metadata_never_connect(self):
        for body in (b"NRS2", b"?" * (nrios.MAX_INSTALL + 1),
                     native()[:44] + bytes(4) + native()[48:],
                     native()[:-1] + b"?", native(abi=2), native(arch=12),
                     native(ident=0), native(version=0), native(reserved=1),
                     native(code=b"ab"), native(code=b"abcde"), native(declared=4),
                     native(name=b""), native(name=b"test\0extra"), native(name=b"\xff"),
                     native(entry=1), native(entry=8), native(arch=8, entry=2),
                     native(stack=0), native(stack=31), native(arch=2, stack=272),
                     native(arch=3, code=b"x" * 388), native(arch=15, stack=528)):
            with self.subTest(body=body[:55]):
                self.invoke(body, info(), connects=False)

    def test_mismatch_and_unavailable_device_only_get_info(self):
        for report in (info(arch=5), info(abi=2), info(slots=0), info(code=4),
                       info(stack=16), info()[:-1], info()+b"\0",
                       nrios.DeviceStatus(2), TimeoutError("no response")):
            with self.subTest(report=report):
                self.invoke(native(), report)


if __name__ == "__main__":
    unittest.main()
