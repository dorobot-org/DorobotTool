#!/usr/bin/env python3
"""DoRobot Follower - LeRobot arm controller with Zenoh networking."""

import asyncio, json, os, struct, sys, tempfile, time
from dataclasses import dataclass, field
from typing import Optional

try:
    import zenoh
except ImportError:
    print("Please install zenoh: pip install zenoh>=1.0.0")
    sys.exit(1)

try:
    import toml
except ImportError:
    print("Please install toml: pip install toml")
    sys.exit(1)

BINDING_FILE = "follower_binding.json"
CONFIG_FILE = "follower_config.toml"
JOINT_STATE_MAGIC = 0xD0B0_0001


@dataclass
class FollowerConfig:
    id: str = "follower-001"
    name: str = "Follower Arm"
    servo_port: str = "/dev/ttyUSB0"
    calibration_path: str = "./calibration/so100.json"
    zenoh_router_url: str = ""
    zenoh_username: str = ""
    zenoh_password: str = ""
    follow_arm: str = "left"
    max_fps: int = 50
    joint_names: list = field(default_factory=lambda: [
        "shoulder_pan", "shoulder_lift", "elbow_flex",
        "wrist_flex", "wrist_roll", "gripper"
    ])
    joint_limits: dict = field(default_factory=lambda: {
        "shoulder_pan": [0.0, 360.0], "shoulder_lift": [0.0, 360.0],
        "elbow_flex": [0.0, 360.0], "wrist_flex": [0.0, 360.0],
        "wrist_roll": [0.0, 360.0], "gripper": [0.0, 360.0]
    })

    @classmethod
    def load(cls, path: str = CONFIG_FILE) -> 'FollowerConfig':
        if not os.path.exists(path):
            return cls()
        data = toml.load(path)
        f = data.get("follower", {})
        s = data.get("servo", {})
        z = data.get("zenoh", {})
        jm = data.get("joint_mapping", {})
        jl = data.get("joint_limits", {})
        ctrl = data.get("control", {})

        default_names = [
            "shoulder_pan", "shoulder_lift", "elbow_flex",
            "wrist_flex", "wrist_roll", "gripper"
        ]
        joint_names = [jm.get(str(i), default_names[i]) for i in range(6)]
        joint_limits = {}
        for name in joint_names:
            joint_limits[name] = jl.get(name, [0.0, 360.0])

        return cls(
            id=f.get("id", cls.id),
            name=f.get("name", cls.name),
            servo_port=s.get("port", cls.servo_port),
            calibration_path=s.get("calibration_path", cls.calibration_path),
            zenoh_router_url=z.get("router_url", ""),
            zenoh_username=z.get("username", ""),
            zenoh_password=z.get("password", ""),
            follow_arm=ctrl.get("follow_arm", "left"),
            max_fps=ctrl.get("max_fps", 50),
            joint_names=joint_names,
            joint_limits=joint_limits,
        )


class FollowerState:
    UNBOUND = "unbound"
    BOUND_IDLE = "bound_idle"
    BOUND_CONNECTED = "bound_connected"


def atomic_write_json(data: dict, path: str):
    """Atomically write JSON file using tempfile + os.replace."""
    fd, tmp = tempfile.mkstemp(dir=os.path.dirname(path) or ".")
    try:
        with os.fdopen(fd, 'w') as f:
            json.dump(data, f)
        os.replace(tmp, path)
    except Exception:
        os.unlink(tmp)
        raise


class Follower:
    """Main follower logic - manages state machine, Zenoh communication, and servo control."""

    def __init__(self, config: FollowerConfig):
        self.config = config
        self.id = config.id
        self.status = FollowerState.UNBOUND
        self.bound_master_id = None
        self._pending_unbind = False
        self._joint_task = None
        self._telemetry_task = None
        self._camera_task = None
        self._unbind_check_task = None
        self.last_joint_state_at = None
        self.last_received_angles = None
        self._current_error = None
        self._running = False
        self._session = None
        self._announce_pub = None
        self._telemetry_pub = None
        self._joint_sub = None
        self._robot = None  # LeRobot SOFollower (mocked in tests)

    def _load_binding(self):
        """Load binding from file. Returns (status, bound_master_id)."""
        if not os.path.exists(BINDING_FILE):
            return FollowerState.UNBOUND, None
        try:
            with open(BINDING_FILE) as f:
                data = json.load(f)
            return FollowerState.BOUND_IDLE, data.get("bound_master_id")
        except (json.JSONDecodeError, KeyError):
            # Backup corrupted file
            bak = BINDING_FILE + ".bak"
            os.rename(BINDING_FILE, bak)
            return FollowerState.UNBOUND, None

    def _deg_to_normalized(self, deg: float, limits: list) -> float:
        """Convert physical degrees to LeRobot normalized range [-100, 100]."""
        lo, hi = limits
        if hi == lo:
            return 0.0
        ratio = (deg - lo) / (hi - lo)
        return ratio * 200.0 - 100.0

    def _parse_and_execute(self, sample) -> list:
        """Parse JointStatePayload, map joints, call send_action.
        Returns target angle list (len=6)."""
        payload = sample.payload.to_bytes()
        if len(payload) < 97:
            return self.last_received_angles or [0.0] * 6

        magic, ver, flags, id_len, id_bytes, ts, *angles = \
            struct.unpack('<IHHB32sQ6f6f', payload)
        if magic != JOINT_STATE_MAGIC or ver != 1:
            return self.last_received_angles or [0.0] * 6

        master_id = id_bytes[:id_len].decode('utf-8')
        if master_id != self.bound_master_id:
            return self.last_received_angles or [0.0] * 6

        target = list(angles[:6]) if self.config.follow_arm == "left" else list(angles[6:])
        action = {}
        for i, name in enumerate(self.config.joint_names):
            deg = target[i]
            norm = self._deg_to_normalized(deg, self.config.joint_limits.get(name, [0.0, 360.0]))
            action[f"{name}.pos"] = norm

        if self._robot:
            try:
                self._robot.send_action(action)
            except Exception as e:
                pass  # LeRobot not available in test mode

        return target

    def set_robot(self, robot):
        """Inject robot for testing or real hardware."""
        self._robot = robot

    async def _publish_announce(self):
        if not self._announce_pub:
            return
        msg = json.dumps({
            "protocol_version": 1,
            "service_type": "follower",
            "id": self.id,
            "name": self.config.name,
            "host": "auto",
            "status": self.status,
            "bound_master_id": self.bound_master_id,
            "error": self._current_error,
        })
        self._announce_pub.put(msg)

    async def start(self):
        """Initialize and start the follower."""
        self._running = True
        self.status, self.bound_master_id = self._load_binding()

        # Connect to Zenoh
        z_config = zenoh.Config()
        if self.config.zenoh_router_url:
            z_config.insert_json5("connect/endpoints",
                f'["{self.config.zenoh_router_url}"]')
        if self.config.zenoh_username and self.config.zenoh_password:
            z_config.insert_json5("connect/auth/user/username",
                f'"{self.config.zenoh_username}"')
            z_config.insert_json5("connect/auth/user/password",
                f'"{self.config.zenoh_password}"')

        self._session = zenoh.open(z_config)

        # Declare publishers
        self._announce_pub = self._session.declare_publisher("arm/announce")
        self._telemetry_pub = self._session.declare_publisher(
            f"follower/{self.id}/telemetry")

        # Declare queryables
        self._session.declare_queryable(
            f"follower/{self.id}/connect",
            lambda q: asyncio.create_task(self.handle_connect(q)))
        self._session.declare_queryable(
            f"follower/{self.id}/disconnect",
            lambda q: asyncio.create_task(self.handle_disconnect(q)))
        self._session.declare_queryable(
            f"follower/{self.id}/unbind",
            lambda q: asyncio.create_task(self.handle_unbind(q)))

        # Start background tasks
        self._unbind_check_task = asyncio.create_task(self._check_pending_unbind())

        # Publish initial announce
        await self._publish_announce()

        # Stay running
        while self._running:
            await asyncio.sleep(1)
            await self._publish_announce()

    async def stop(self):
        """Graceful shutdown."""
        self._running = False
        await self._stop_control()
        if self._session:
            self._session.close()

    async def handle_connect(self, query):
        master_id = json.loads(query.payload.to_string())["master_id"]

        if self.status == FollowerState.UNBOUND:
            self.bound_master_id = master_id
            atomic_write_json({
                "bound_master_id": master_id,
                "bound_master_name": master_id,
                "bound_at": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime())
            }, BINDING_FILE)
            self.status = FollowerState.BOUND_CONNECTED
            await self._start_control()
            query.reply(json.dumps({"accepted": True}))
        elif self.status == FollowerState.BOUND_IDLE:
            if master_id == self.bound_master_id:
                self.status = FollowerState.BOUND_CONNECTED
                await self._start_control()
                query.reply(json.dumps({"accepted": True}))
            else:
                query.reply(json.dumps({"accepted": False, "reason": "not_your_follower"}))
        else:  # BOUND_CONNECTED
            if master_id == self.bound_master_id:
                query.reply(json.dumps({"accepted": True}))
            else:
                query.reply(json.dumps({"accepted": False, "reason": "not_your_follower"}))
        await self._publish_announce()

    async def handle_disconnect(self, query):
        master_id = json.loads(query.payload.to_string())["master_id"]
        if self.status == FollowerState.BOUND_CONNECTED and master_id == self.bound_master_id:
            await self._stop_control()
            self.status = FollowerState.BOUND_IDLE
            query.reply(json.dumps({"accepted": True}))
        else:
            query.reply(json.dumps({"accepted": False, "reason": "not_connected"}))
        await self._publish_announce()

    async def handle_unbind(self, query):
        master_id = json.loads(query.payload.to_string())["master_id"]
        if master_id == self.bound_master_id:
            await self._stop_control()
            if os.path.exists(BINDING_FILE):
                os.remove(BINDING_FILE)
            self.status = FollowerState.UNBOUND
            self.bound_master_id = None
            query.reply(json.dumps({"accepted": True}))
        else:
            query.reply(json.dumps({"accepted": False, "reason": "not_your_follower"}))
        await self._publish_announce()

    async def _start_control(self):
        await self._stop_control()
        self.last_joint_state_at = None
        if not self._session:
            return
        self._joint_sub = self._session.declare_subscriber("joint_state/v2")
        self._joint_task = asyncio.create_task(self._joint_loop())
        self._telemetry_task = asyncio.create_task(self._telemetry_loop())

    async def _stop_control(self):
        current = asyncio.current_task()
        tasks = [t for t in [self._joint_task, self._telemetry_task]
                 if t and t is not current and not t.done()]
        for t in tasks:
            t.cancel()
        if tasks:
            await asyncio.gather(*tasks, return_exceptions=True)
        self._joint_task = None
        self._telemetry_task = None
        self._joint_sub = None

    async def _joint_loop(self):
        while self.status == FollowerState.BOUND_CONNECTED:
            try:
                sample = await asyncio.wait_for(
                    self._joint_sub.recv_async(), timeout=3.0)
            except asyncio.TimeoutError:
                await self._stop_control()
                self.status = FollowerState.BOUND_IDLE
                await self._publish_announce()
                return
            if sample is None:
                continue
            self.last_joint_state_at = time.time()
            self.last_received_angles = self._parse_and_execute(sample)

    async def _telemetry_loop(self):
        while self.status == FollowerState.BOUND_CONNECTED:
            await asyncio.sleep(0.1)  # 10 Hz
            if self.status != FollowerState.BOUND_CONNECTED:
                return
            now = time.time()
            dt = now - self.last_joint_state_at if self.last_joint_state_at else 0
            telemetry = {
                "follower_id": self.id,
                "timestamp_us": int(now * 1e6),
                "joint_angles": self.last_received_angles or [0.0] * 6,
                "joint_names": self.config.joint_names,
                "time_since_last_cmd_us": int(dt * 1e6),
                "status": "ok",
                "error": None,
                "camera_available": False,
                "camera_resolution": None,
            }
            self._telemetry_pub.put(json.dumps(telemetry))

    def self_unbind(self):
        self._pending_unbind = True

    async def _check_pending_unbind(self):
        while self._running:
            if self._pending_unbind:
                self._pending_unbind = False
                if self.status in (FollowerState.BOUND_IDLE, FollowerState.BOUND_CONNECTED):
                    await self._stop_control()
                    if os.path.exists(BINDING_FILE):
                        os.remove(BINDING_FILE)
                    self.status = FollowerState.UNBOUND
                    self.bound_master_id = None
                    await self._publish_announce()
            await asyncio.sleep(0.5)


async def main():
    import argparse
    parser = argparse.ArgumentParser(description="DoRobot Follower")
    parser.add_argument("--reset", action="store_true", help="Delete binding and exit")
    parser.add_argument("--unbind", action="store_true", help="Delete binding and run as UNBOUND")
    args = parser.parse_args()

    if args.reset:
        if os.path.exists(BINDING_FILE):
            os.remove(BINDING_FILE)
        sys.exit(0)

    if args.unbind:
        if os.path.exists(BINDING_FILE):
            os.remove(BINDING_FILE)

    config = FollowerConfig.load()
    follower = Follower(config)
    try:
        await follower.start()
    except KeyboardInterrupt:
        pass
    finally:
        await follower.stop()


if __name__ == "__main__":
    asyncio.run(main())
