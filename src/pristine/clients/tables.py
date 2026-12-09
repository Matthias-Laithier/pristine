from collections.abc import Callable, Iterator
from dataclasses import dataclass

lazy from tree_sitter import Node

from pristine.clients.injection.python import python_injected_clients
from pristine.clients.injection.script import script_injected_clients
from pristine.clients.libraries import (
    PYTHON_CLIENTS,
    PYTHON_MODEL_CLIENTS,
    SCRIPT_CLIENTS,
    SCRIPT_MODEL_CLIENTS,
)
from pristine.clients.python_imports import python_import_targets
from pristine.clients.script_imports import script_import_modules
from pristine.services.grammars import SCRIPT_LANGUAGES
from pristine.syntax.parsing import ParsedFile

type ImportReader = Callable[[Node | ParsedFile, frozenset[str] | None], Iterator[tuple[str, int]]]
type InjectedReader = Callable[[Node | ParsedFile], Iterator[tuple[str, int]]]


@dataclass(frozen=True)
class ClientImport:
    line: int
    client: str


@dataclass(frozen=True)
class ClientTable:
    packages: frozenset[str]
    model_packages: frozenset[str]
    separator: str
    read_imports: ImportReader
    read_injected: InjectedReader

    def clients(self, source: Node | ParsedFile) -> list[ClientImport]:
        return self.matches([*self.read_imports(source, self.packages), *self.read_injected(source)], self.packages)

    def model_clients(self, source: Node | ParsedFile) -> list[ClientImport]:
        return self.matches(list(self.read_imports(source, self.model_packages)), self.model_packages)

    def matches(self, modules: list[tuple[str, int]], packages: frozenset[str]) -> list[ClientImport]:
        imports = [(line, self.package_of(module, packages)) for module, line in modules]
        return [ClientImport(line, client) for line, client in imports if client is not None]

    def package_of(self, module: str, packages: frozenset[str]) -> str | None:
        if module in packages:
            return module
        sep = self.separator
        index = module.find(sep)
        while index != -1:
            prefix = module[:index]
            if prefix in packages:
                return prefix
            index = module.find(sep, index + 1)
        return None


SCRIPT_TABLE = ClientTable(
    frozenset(SCRIPT_CLIENTS),
    frozenset(SCRIPT_MODEL_CLIENTS),
    "/",
    script_import_modules,
    script_injected_clients,
)
CLIENT_TABLES = {
    "python": ClientTable(
        frozenset(PYTHON_CLIENTS),
        frozenset(PYTHON_MODEL_CLIENTS),
        ".",
        python_import_targets,
        python_injected_clients,
    ),
    **dict.fromkeys(SCRIPT_LANGUAGES, SCRIPT_TABLE),
}


def client_table(language: str) -> ClientTable | None:
    return CLIENT_TABLES.get(language)


def library_names(clients: list[ClientImport]) -> str:
    return ", ".join(sorted({client.client for client in clients}))
