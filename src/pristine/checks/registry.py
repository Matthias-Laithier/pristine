from functools import cache, lru_cache

from pristine.checks.definitions import FileCheck, PathCheck
from pristine.services.grammars import SCRIPT_LANGUAGES
lazy from pristine.checks.boundaries.backend import cache_and_queues, resource_lifecycle, sqlalchemy_async
lazy from pristine.checks.boundaries.backend.fastapi_lifecycle import check as fastapi_lifecycle
lazy from pristine.checks.boundaries.backend.loop_queries import check as loop_queries
lazy from pristine.checks.boundaries.backend.pydantic_perf import check as pydantic_perf
lazy from pristine.checks.boundaries.data_flow import interpolated_logs, production_test_backdoors, pydantic_v1
lazy from pristine.checks.boundaries.data_flow.boundary_parsing import check as boundary_parsing
lazy from pristine.checks.boundaries.data_flow.injection import check as injection
lazy from pristine.checks.boundaries.data_flow.scattered_settings import check as scattered_settings
lazy from pristine.checks.boundaries.data_flow.secret_logging import check as secret_logging
lazy from pristine.checks.boundaries.data_flow.security_hygiene import check as security_hygiene
lazy from pristine.checks.boundaries.execution import (
    async_blocking,
    manual_retries,
    task_ownership,
    tenacity_bounds,
)
lazy from pristine.checks.boundaries.execution.http_responses import check as http_responses
lazy from pristine.checks.boundaries.execution.python_pitfalls import check as python_pitfalls
lazy from pristine.checks.boundaries.execution.script_pitfalls import check as script_pitfalls
lazy from pristine.checks.boundaries.execution.swallowed_failures import check as swallowed_failures
lazy from pristine.checks.boundaries.execution.transport_safety import check as transport_safety
lazy from pristine.checks.boundaries.execution.unbounded_calls import check as unbounded_calls
lazy from pristine.checks.boundaries.execution.unbounded_fan_out import check as unbounded_fan_out
lazy from pristine.checks.boundaries.frontend import (
    banned_use_effect,
    hooks_rules,
    index_keys,
    jsx_accessibility,
    vite_tailwind,
)
lazy from pristine.checks.boundaries.frontend.react import (
    component_complexity,
    render_safety,
    router_and_ui,
    tailwind_tokens,
    zod_type_drift,
)
lazy from pristine.checks.boundaries.frontend.react.agent_patterns import check as agent_patterns
lazy from pristine.checks.boundaries.frontend.react.query_safety import check as query_safety
lazy from pristine.checks.composition import (
    concrete_inheritance,
    directory_direction,
    edited_migrations,
    export_contract,
    import_cycles,
    stateless_classes,
)
lazy from pristine.checks.composition.architecture import (
    bundle_hygiene,
    contract_strings,
    coupling_budgets,
    facade_boundaries,
)
lazy from pristine.checks.composition.architecture.dead_modules import check as dead_modules
lazy from pristine.checks.composition.architecture.declared_deps import check as declared_deps
lazy from pristine.checks.composition.architecture.fullstack_parity import check as fullstack_parity
lazy from pristine.checks.composition.architecture.singleton_resources import check as singleton_resources
lazy from pristine.checks.composition.contract_boundaries import check as contract_boundaries
lazy from pristine.checks.composition.import_time_work import check as import_time_work
lazy from pristine.checks.composition.parameter_mutation import check as parameter_mutation
lazy from pristine.checks.core.placement import (
    asset_location,
    feature_cohesion,
    init_files,
    module_cohesion,
    module_gravity,
    path_ownership,
    service_location,
)
lazy from pristine.checks.core.placement.global_placement import check as global_placement
lazy from pristine.checks.core.placement.layout import directory_grouping
lazy from pristine.checks.core.readability import (
    dispatch_chains,
    empty_bodies,
    file_size,
    function_size,
    greppable_names,
    nested_components,
    nesting,
)
lazy from pristine.checks.core.readability.agent_integrity import bypasses, code_golf, stubs
lazy from pristine.checks.core.readability.agent_integrity.encoded_data import check as encoded_data
lazy from pristine.checks.core.readability.banned_python import (
    banned_dunder_all,
    banned_match,
    redundant_import_aliases,
    reexport_barrels,
)
lazy from pristine.checks.core.readability.comments import check as comments
lazy from pristine.checks.core.readability.duplicate_types import check as duplicate_types
lazy from pristine.checks.core.readability.function_clones import check as function_clones
lazy from pristine.checks.core.readability.structural_clones import check as structural_clones
lazy from pristine.checks.core.values import model_settings_literals, naive_datetimes, type_escapes
lazy from pristine.checks.core.values.global_mutation import check as global_mutation
lazy from pristine.checks.testing import (
    location_of_tests,
    model_clients_in_tests,
    private_access_in_tests,
    reachability_of_tests,
    rtl_craft,
)
lazy from pristine.checks.testing.dependent_oracles import check as dependent_oracles
lazy from pristine.checks.testing.mock_discipline import check as mock_discipline
lazy from pristine.checks.testing.nondeterministic_tests import check as nondeterministic_tests
lazy from pristine.checks.testing.skipped_tests import check as skipped_tests
lazy from pristine.checks.testing.weak_tests import check as weak_tests


@cache
def _shared_file_checks() -> tuple[FileCheck, ...]:
    return (
        *(m.CHECK for m in (file_size, function_size, nesting, comments, global_placement, service_location)),
        *(m.CHECK for m in (dispatch_chains, greppable_names, path_ownership, stubs, code_golf, concrete_inheritance)),
        *(m.CHECK for m in (stateless_classes, import_time_work, scattered_settings, unbounded_calls)),
        *(m.CHECK for m in (swallowed_failures, task_ownership, injection, async_blocking, unbounded_fan_out)),
        *(m.CHECK for m in (interpolated_logs, global_mutation, parameter_mutation, model_settings_literals)),
        *(m.CHECK for m in (type_escapes, boundary_parsing, http_responses, manual_retries, transport_safety)),
        *(m.CHECK for m in (secret_logging, loop_queries, production_test_backdoors, security_hygiene)),
        *(m.CHECK for m in (private_access_in_tests, nondeterministic_tests, dependent_oracles)),
        *(m.CHECK for m in (model_clients_in_tests, skipped_tests, weak_tests, mock_discipline)),
    )


@cache
def _python_only_file_checks() -> tuple[FileCheck, ...]:
    return (
        *(m.CHECK for m in (init_files, empty_bodies, banned_match, banned_dunder_all)),
        *(m.CHECK for m in (redundant_import_aliases, reexport_barrels, bypasses, encoded_data, naive_datetimes)),
        *(m.CHECK for m in (tenacity_bounds, pydantic_v1, resource_lifecycle)),
        *(m.CHECK for m in (cache_and_queues, fastapi_lifecycle, sqlalchemy_async, pydantic_perf, python_pitfalls)),
    )


@cache
def _script_only_file_checks() -> tuple[FileCheck, ...]:
    return (
        *(m.CHECK for m in (nested_components, zod_type_drift, tailwind_tokens, component_complexity)),
        *(m.CHECK for m in (export_contract, bundle_hygiene, banned_use_effect, index_keys, jsx_accessibility)),
        *(m.CHECK for m in (hooks_rules, vite_tailwind, render_safety, query_safety, router_and_ui)),
        *(m.CHECK for m in (script_pitfalls, agent_patterns, rtl_craft)),
    )


@lru_cache(maxsize=16)
def file_checks_for(language: str) -> tuple[FileCheck, ...]:
    if language == "python":
        return (*_shared_file_checks(), *_python_only_file_checks())
    if language in SCRIPT_LANGUAGES:
        return (*_shared_file_checks(), *_script_only_file_checks())
    return _shared_file_checks()


@cache
def file_checks() -> tuple[FileCheck, ...]:
    return (
        *(m.CHECK for m in (file_size, function_size, nesting, comments, global_placement, service_location)),
        *(m.CHECK for m in (dispatch_chains, greppable_names, nested_components, path_ownership, zod_type_drift)),
        *(m.CHECK for m in (tailwind_tokens, component_complexity, init_files, empty_bodies)),
        *(m.CHECK for m in (stubs, code_golf, banned_match, banned_dunder_all)),
        *(m.CHECK for m in (redundant_import_aliases, reexport_barrels, bypasses, encoded_data)),
        *(
            m.CHECK
            for m in (concrete_inheritance, stateless_classes, export_contract, import_time_work, bundle_hygiene)
        ),
        *(m.CHECK for m in (scattered_settings, unbounded_calls, swallowed_failures, task_ownership, injection)),
        *(m.CHECK for m in (async_blocking, unbounded_fan_out, interpolated_logs, global_mutation, parameter_mutation)),
        *(m.CHECK for m in (model_settings_literals, type_escapes, naive_datetimes, boundary_parsing, http_responses)),
        *(m.CHECK for m in (manual_retries, transport_safety, banned_use_effect, index_keys, jsx_accessibility)),
        *(m.CHECK for m in (tenacity_bounds, pydantic_v1, hooks_rules, vite_tailwind, secret_logging)),
        *(m.CHECK for m in (resource_lifecycle, cache_and_queues, fastapi_lifecycle, sqlalchemy_async, loop_queries)),
        *(m.CHECK for m in (pydantic_perf, render_safety, query_safety, router_and_ui, production_test_backdoors)),
        *(m.CHECK for m in (security_hygiene, script_pitfalls, python_pitfalls, agent_patterns)),
        *(m.CHECK for m in (private_access_in_tests, nondeterministic_tests, dependent_oracles)),
        *(m.CHECK for m in (model_clients_in_tests, skipped_tests, weak_tests, rtl_craft, mock_discipline)),
    )


@cache
def path_checks() -> tuple[PathCheck, ...]:
    return (
        *(m.CHECK for m in (asset_location, directory_grouping, function_clones, feature_cohesion, module_gravity)),
        *(m.CHECK for m in (module_cohesion, structural_clones, duplicate_types, import_cycles, directory_direction)),
        *(m.CHECK for m in (contract_boundaries, facade_boundaries, coupling_budgets, singleton_resources)),
        *(m.CHECK for m in (dead_modules, contract_strings, fullstack_parity, declared_deps, edited_migrations)),
        *(m.CHECK for m in (location_of_tests, reachability_of_tests)),
    )


def __getattr__(name: str) -> tuple[FileCheck, ...] | tuple[PathCheck, ...]:
    if name == "FILE_CHECKS":
        return file_checks()
    if name == "PATH_CHECKS":
        return path_checks()
    raise AttributeError(f"module {__name__!r} has no attribute {name!r}")
