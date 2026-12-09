from pathlib import Path, PurePath

from pristine.contract.loading import contract_relative, load_contract
from pristine.contract.schema import ContractError

SERVICES_DIRECTORY = "services"


def _matches_dir(path: str, entry: str, root_dir: str | None) -> bool:
    if not (c := entry.strip().strip("/")):
        return False
    if "/" not in c and "*" not in c:
        return c in PurePath(path).parent.parts
    return (rel := PurePath(contract_relative(path, root_dir))).full_match(c) or rel.full_match(f"{c}/**")


def is_in_service_dir(path: str) -> bool:
    if SERVICES_DIRECTORY in PurePath(path).parent.parts:
        return True
    try:
        contract = load_contract(Path(path))
    except ContractError:
        return False
    return any(_matches_dir(path, e, contract.root_dir) for e in contract.service_dirs)
