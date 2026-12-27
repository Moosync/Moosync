APP_NAME = "Moosync"
VERSION = "12.0.0"
RELEASE = "1"

def _compute_android_version_code(version, release):
    core = version.split("-")[0].split("+")[0]
    parts = [int(p) for p in core.split(".")]
    major = parts[0] if len(parts) > 0 else 0
    minor = parts[1] if len(parts) > 1 else 0
    patch = parts[2] if len(parts) > 2 else 0
    return major * 1000000 + minor * 10000 + patch * 100 + int(release)

ANDROID_VERSION_CODE = _compute_android_version_code(VERSION, RELEASE)
