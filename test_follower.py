"""Tests for lerobot_follower.py"""

import json, os, sys, tempfile, time, types, unittest
from unittest.mock import MagicMock, patch, AsyncMock

# Add parent dir to path
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

# Stub out heavy/optional runtime dependencies so the module imports cleanly
# in a test environment without zenoh/toml installed.
if 'zenoh' not in sys.modules:
    _zenoh = types.ModuleType('zenoh')
    _zenoh.Config = MagicMock
    _zenoh.open = MagicMock
    sys.modules['zenoh'] = _zenoh
if 'toml' not in sys.modules:
    _toml = types.ModuleType('toml')
    _toml.load = lambda path: {}
    sys.modules['toml'] = _toml

from lerobot_follower import (
    Follower, FollowerState, FollowerConfig, BINDING_FILE,
    atomic_write_json, JOINT_STATE_MAGIC
)

import asyncio

# Use the project-local tmp/ directory for any test temporaries.
TMP_DIR = os.path.join(os.path.dirname(os.path.abspath(__file__)), "tmp")
os.makedirs(TMP_DIR, exist_ok=True)


class MockZenohSample:
    def __init__(self, payload_bytes):
        self._payload = MagicMock()
        self._payload.to_bytes.return_value = payload_bytes

    @property
    def payload(self):
        return self._payload


class TestFollowerConfig(unittest.TestCase):
    def test_default_config(self):
        cfg = FollowerConfig()
        self.assertEqual(cfg.id, "follower-001")
        self.assertEqual(cfg.name, "Follower Arm")

    def test_load_from_dict(self):
        # Test loading via TOML-like dict
        cfg = FollowerConfig()
        cfg2 = FollowerConfig(
            id="test-001", name="Test Arm", servo_port="/dev/ttyACM0")
        self.assertEqual(cfg2.id, "test-001")


class TestAtomicWrite(unittest.TestCase):
    def setUp(self):
        self.tmpdir = tempfile.mkdtemp(dir=TMP_DIR)
        self.path = os.path.join(self.tmpdir, "test.json")

    def tearDown(self):
        if os.path.exists(self.path):
            os.remove(self.path)
        os.rmdir(self.tmpdir)

    def test_atomic_write_and_read(self):
        atomic_write_json({"key": "value"}, self.path)
        with open(self.path) as f:
            data = json.load(f)
        self.assertEqual(data["key"], "value")


class TestFollowerStateMachine(unittest.TestCase):
    def setUp(self):
        self.cfg = FollowerConfig(id="test-follower", name="Test")
        self.f = Follower(self.cfg)
        self.f._announce_pub = MagicMock()
        self.f._announce_pub.put = MagicMock()
        self.f._telemetry_pub = MagicMock()
        self.f._telemetry_pub.put = MagicMock()
        # Set up mock robot
        self.mock_robot = MagicMock()
        self.mock_robot.send_action = MagicMock()
        self.f._robot = self.mock_robot

    def test_initial_state(self):
        self.assertEqual(self.f.status, FollowerState.UNBOUND)
        self.assertIsNone(self.f.bound_master_id)

    def test_connect_from_unbound(self):
        query = MagicMock()
        query.payload.to_string.return_value = json.dumps({"master_id": "m1", "master_name": "M1"})
        query.reply = MagicMock()

        with patch('lerobot_follower.atomic_write_json') as mock_write:
            asyncio.run(self._run_handle_connect(query))

        self.assertEqual(self.f.status, FollowerState.BOUND_CONNECTED)
        self.assertEqual(self.f.bound_master_id, "m1")
        mock_write.assert_called_once()
        query.reply.assert_called_once()

    def test_connect_rejected_wrong_master(self):
        self.f.status = FollowerState.BOUND_IDLE
        self.f.bound_master_id = "m1"

        query = MagicMock()
        query.payload.to_string.return_value = json.dumps({"master_id": "m2"})
        query.reply = MagicMock()

        asyncio.run(self._run_handle_connect(query))

        self.assertEqual(self.f.status, FollowerState.BOUND_IDLE)
        args = json.loads(query.reply.call_args[0][0])
        self.assertFalse(args["accepted"])

    def test_disconnect(self):
        self.f.status = FollowerState.BOUND_CONNECTED
        self.f.bound_master_id = "m1"

        query = MagicMock()
        query.payload.to_string.return_value = json.dumps({"master_id": "m1"})
        query.reply = MagicMock()

        asyncio.run(self._run_handle_disconnect(query))

        self.assertEqual(self.f.status, FollowerState.BOUND_IDLE)
        args = json.loads(query.reply.call_args[0][0])
        self.assertTrue(args["accepted"])

    def test_unbind(self):
        self.f.status = FollowerState.BOUND_IDLE
        self.f.bound_master_id = "m1"

        query = MagicMock()
        query.payload.to_string.return_value = json.dumps({"master_id": "m1"})
        query.reply = MagicMock()

        asyncio.run(self._run_handle_unbind(query))

        self.assertEqual(self.f.status, FollowerState.UNBOUND)
        self.assertIsNone(self.f.bound_master_id)

    def test_idempotent_disconnect_when_idle(self):
        self.f.status = FollowerState.BOUND_IDLE
        self.f.bound_master_id = "m1"

        query = MagicMock()
        query.payload.to_string.return_value = json.dumps({"master_id": "m1"})
        query.reply = MagicMock()

        asyncio.run(self._run_handle_disconnect(query))

        self.assertEqual(self.f.status, FollowerState.BOUND_IDLE)  # unchanged
        args = json.loads(query.reply.call_args[0][0])
        self.assertFalse(args["accepted"])

    def test_payload_parsing_valid(self):
        self.f.status = FollowerState.BOUND_CONNECTED
        self.f.bound_master_id = "m1"

        import struct
        master_id_bytes = b"m1" + b'\x00' * 30
        payload = struct.pack('<IHHB32sQ6f6f',
            JOINT_STATE_MAGIC, 1, 0, 2, master_id_bytes, 1234567890,
            10.0, 20.0, 30.0, 40.0, 50.0, 60.0,
            0.0, 0.0, 0.0, 0.0, 0.0, 0.0)

        sample = MockZenohSample(payload)
        result = self.f._parse_and_execute(sample)

        self.assertEqual(len(result), 6)
        self.assertAlmostEqual(result[0], 10.0)
        self.assertAlmostEqual(result[5], 60.0)
        self.mock_robot.send_action.assert_called_once()

    def test_payload_rejected_wrong_master(self):
        self.f.status = FollowerState.BOUND_CONNECTED
        self.f.bound_master_id = "m1"

        import struct
        master_id_bytes = b"m2" + b'\x00' * 30
        payload = struct.pack('<IHHB32sQ6f6f',
            JOINT_STATE_MAGIC, 1, 0, 2, master_id_bytes, 1234567890,
            10.0, 20.0, 30.0, 40.0, 50.0, 60.0,
            0.0, 0.0, 0.0, 0.0, 0.0, 0.0)

        sample = MockZenohSample(payload)
        result = self.f._parse_and_execute(sample)

        # Should be rejected, robot not called
        self.mock_robot.send_action.assert_not_called()

    async def _run_handle_connect(self, query):
        await self.f.handle_connect(query)

    async def _run_handle_disconnect(self, query):
        await self.f.handle_disconnect(query)

    async def _run_handle_unbind(self, query):
        await self.f.handle_unbind(query)


if __name__ == "__main__":
    unittest.main()
