import importlib.util
import pathlib
import struct
import unittest

spec = importlib.util.spec_from_file_location("nrios", pathlib.Path(__file__).resolve().parents[1] / "tools" / "nrios.py")
nrios = importlib.util.module_from_spec(spec)
spec.loader.exec_module(nrios)


def package(arch=1, abi=1, stack=512, code=b"abcd"):
    header = struct.pack("<4sHHIIHHHH16s", b"NRA1", arch, abi, 1, 1,
                         len(code), 0, stack, 0, b"test") + nrios.crc(code)
    return header + nrios.crc(header) + code


def info(arch=1, abi=1, slots=2, code=2048, stack=2048):
    return nrios.INFO.pack(arch, abi, slots, code, stack, 0, 0, 0)


class InstallPreflight(unittest.TestCase):
    def test_valid(self):
        nrios.validate_install_target(package(), info())

    def test_signed_envelope(self):
        nrios.validate_install_target(b"NRS2" + bytes(64) + package(), info())

    def test_architecture(self):
        with self.assertRaises(ValueError):
            nrios.validate_install_target(package(arch=5), info())

    def test_abi(self):
        with self.assertRaises(ValueError):
            nrios.validate_install_target(package(abi=2), info())

    def test_storage(self):
        with self.assertRaises(ValueError):
            nrios.validate_install_target(package(), info(slots=0))

    def test_stack_limit(self):
        with self.assertRaises(ValueError):
            nrios.validate_install_target(package(), info(stack=256))

    def test_code_limit(self):
        with self.assertRaises(ValueError):
            nrios.validate_install_target(package(code=b"a"*8), info(code=4))

    def test_corruption(self):
        with self.assertRaises(ValueError):
            nrios.validate_install_target(package()[:-1]+b"x", info())

    def test_truncated(self):
        with self.assertRaises(ValueError):
            nrios.validate_install_target(b"NRS2", info())


if __name__ == "__main__":
    unittest.main()
