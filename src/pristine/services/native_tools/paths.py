from pathlib import Path


def downloader_script_path() -> Path:
    return Path(__file__).with_name("downloader.py")
