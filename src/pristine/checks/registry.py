from pristine.checks.boundaries.backend import (
    cache_and_queues,
    fastapi_lifecycle,
    loop_queries,
    pydantic_perf,
    resource_lifecycle,
    sqlalchemy_async,
)
from pristine.checks.boundaries.data_flow import (
    boundary_parsing,
    injection,
    interpolated_logs,
    pydantic_v1,
    scattered_settings,
    secret_logging,
)
from pristine.checks.boundaries.execution import (
    async_blocking,
    http_responses,
    manual_retries,
    swallowed_failures,
    task_ownership,
    tenacity_bounds,
    transport_safety,
    unbounded_calls,
    unbounded_fan_out,
)
from pristine.checks.boundaries.frontend import (
    banned_use_effect,
    hooks_rules,
    index_keys,
    jsx_accessibility,
    vite_tailwind,
)
from pristine.checks.composition import (
    concrete_inheritance,
    contract_boundaries,
    directory_direction,
    edited_migrations,
    export_contract,
    import_cycles,
    import_time_work,
    parameter_mutation,
    stateless_classes,
)
from pristine.checks.composition.architecture import coupling_budgets, facade_boundaries, singleton_resources
from pristine.checks.core.placement import (
    asset_location,
    directory_grouping,
    feature_cohesion,
    global_placement,
    module_gravity,
    path_ownership,
    service_location,
)
from pristine.checks.core.readability import (
    comments,
    dispatch_chains,
    file_size,
    function_clones,
    function_size,
    greppable_names,
    nested_components,
    nesting,
)
from pristine.checks.core.values import global_mutation, model_settings_literals, naive_datetimes, type_escapes
from pristine.checks.definitions import FileCheck, PathCheck
from pristine.checks.testing import (
    dependent_oracles,
    location_of_tests,
    model_clients_in_tests,
    nondeterministic_tests,
    private_access_in_tests,
    skipped_tests,
    weak_tests,
)

FILE_CHECKS: tuple[FileCheck, ...] = (
    file_size.CHECK,
    function_size.CHECK,
    nesting.CHECK,
    comments.CHECK,
    global_placement.CHECK,
    service_location.CHECK,
    dispatch_chains.CHECK,
    greppable_names.CHECK,
    nested_components.CHECK,
    path_ownership.CHECK,
    concrete_inheritance.CHECK,
    stateless_classes.CHECK,
    export_contract.CHECK,
    import_time_work.CHECK,
    scattered_settings.CHECK,
    unbounded_calls.CHECK,
    swallowed_failures.CHECK,
    task_ownership.CHECK,
    injection.CHECK,
    async_blocking.CHECK,
    unbounded_fan_out.CHECK,
    interpolated_logs.CHECK,
    global_mutation.CHECK,
    parameter_mutation.CHECK,
    model_settings_literals.CHECK,
    type_escapes.CHECK,
    naive_datetimes.CHECK,
    boundary_parsing.CHECK,
    http_responses.CHECK,
    manual_retries.CHECK,
    transport_safety.CHECK,
    banned_use_effect.CHECK,
    index_keys.CHECK,
    jsx_accessibility.CHECK,
    tenacity_bounds.CHECK,
    pydantic_v1.CHECK,
    hooks_rules.CHECK,
    vite_tailwind.CHECK,
    secret_logging.CHECK,
    resource_lifecycle.CHECK,
    cache_and_queues.CHECK,
    fastapi_lifecycle.CHECK,
    sqlalchemy_async.CHECK,
    loop_queries.CHECK,
    pydantic_perf.CHECK,
    private_access_in_tests.CHECK,
    nondeterministic_tests.CHECK,
    dependent_oracles.CHECK,
    model_clients_in_tests.CHECK,
    skipped_tests.CHECK,
    weak_tests.CHECK,
)
PATH_CHECKS: tuple[PathCheck, ...] = (
    asset_location.CHECK,
    directory_grouping.CHECK,
    function_clones.CHECK,
    feature_cohesion.CHECK,
    module_gravity.CHECK,
    import_cycles.CHECK,
    directory_direction.CHECK,
    contract_boundaries.CHECK,
    facade_boundaries.CHECK,
    coupling_budgets.CHECK,
    singleton_resources.CHECK,
    edited_migrations.CHECK,
    location_of_tests.CHECK,
)


def file_checks() -> list[FileCheck]:
    return list(FILE_CHECKS)


def path_checks() -> list[PathCheck]:
    return list(PATH_CHECKS)
