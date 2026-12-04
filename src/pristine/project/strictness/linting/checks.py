from pristine.project.strictness.linting.biome import biome_shortfall
from pristine.project.strictness.linting.ruff import ruff_shortfall
from pristine.project.strictness.linting.typescript import eslint_shortfall

LINT_CHECKS = (ruff_shortfall, eslint_shortfall, biome_shortfall)
