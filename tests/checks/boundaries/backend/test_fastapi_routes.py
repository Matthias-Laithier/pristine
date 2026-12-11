from pristine.checks.boundaries.backend.fastapi_lifecycle.check import CHECK
from pristine.reports.findings import Finding, Severity
from pristine.syntax.parsing import parse_file


def _run(source: str, path: str = "app/routes.py") -> list[Finding]:
    return CHECK.run(parse_file(path, source, "python"))


def test_flags_except_exception_swallowing_http_exception() -> None:
    source = (
        "from fastapi import APIRouter, HTTPException\n"
        "router = APIRouter()\n"
        "@router.get('/bad')\n"
        "async def bad() -> dict[str, str]:\n"
        "    try:\n"
        "        raise HTTPException(status_code=404, detail='missing')\n"
        "    except Exception:\n"
        "        return {'error': 'oops'}\n"
        "@router.get('/bare')\n"
        "async def bare() -> dict[str, str]:\n"
        "    try:\n"
        "        raise HTTPException(status_code=400, detail='bad')\n"
        "    except:\n"
        "        return {'error': 'oops'}\n"
        "@router.get('/good')\n"
        "async def good() -> dict[str, str]:\n"
        "    try:\n"
        "        raise HTTPException(status_code=404, detail='missing')\n"
        "    except HTTPException:\n"
        "        raise\n"
        "    except Exception:\n"
        "        return {'error': 'oops'}\n"
    )
    findings = _run(source)
    assert [(f.line, f.severity) for f in findings] == [(7, Severity.ERROR), (13, Severity.ERROR)]
    assert "turns 4xx responses into 500s" in findings[0].message


def test_flags_legacy_default_arg_params_and_ignores_pathlib_and_annotated() -> None:
    source = (
        "from pathlib import Path as FsPath\n"
        "from typing import Annotated\n"
        "from fastapi import APIRouter, Body, Cookie, Depends, File, Form, Header, Path, Query\n"
        "router = APIRouter()\n"
        "def get_user(db=Depends(get_db), token: str = Header(...)) -> object:\n"
        "    return db\n"
        "@router.post('/items/{item_id}')\n"
        "async def create_item(\n"
        "    item_id: int = Path(...), q: str = Query(''), payload: dict[str, str] = Body(...),\n"
        "    sid: str = Cookie(''), title: str = Form(''), raw: bytes = File(...),\n"
        "    ok: Annotated[int, Query()] = 1, fs: FsPath = FsPath('.'),\n"
        ") -> dict[str, int]:\n"
        "    return {'id': item_id}\n"
    )
    findings = _run(source)
    assert [(f.line, f.severity) for f in findings] == [
        (5, Severity.WARNING),
        (5, Severity.WARNING),
        (9, Severity.WARNING),
        (9, Severity.WARNING),
        (9, Severity.WARNING),
        (10, Severity.WARNING),
        (10, Severity.WARNING),
        (10, Severity.WARNING),
    ]


def test_flags_direct_orm_returns_without_response_model() -> None:
    source = (
        "from typing import Annotated, Any\n"
        "from fastapi import APIRouter, Depends\n"
        "from sqlalchemy import select\n"
        "from sqlalchemy.ext.asyncio import AsyncSession\n"
        "router = APIRouter()\n"
        "class User(Base):\n"
        "    pass\n"
        "@router.get('/a/{uid}')\n"
        "async def get_a(uid: int, session: Annotated[AsyncSession, Depends(get_db)]):\n"
        "    return await session.get(User, uid)\n"
        "@router.get('/b')\n"
        "async def get_b(session: Annotated[AsyncSession, Depends(get_db)]) -> Any:\n"
        "    res = await session.execute(select(User))\n"
        "    return res.scalars().all()\n"
        "@router.get('/c/{uid}')\n"
        "async def get_c(uid: int, session: Annotated[AsyncSession, Depends(get_db)]) -> User:\n"
        "    user = await session.scalar(select(User))\n"
        "    return user\n"
    )
    findings = _run(source)
    assert [(f.line, f.severity) for f in findings] == [
        (10, Severity.WARNING),
        (14, Severity.WARNING),
        (18, Severity.WARNING),
    ]
    assert "MissingGreenlet" in findings[0].message


def test_allows_orm_returns_with_response_model_or_safe_return_type() -> None:
    source = (
        "from typing import Annotated\n"
        "from fastapi import APIRouter, Depends\n"
        "from pydantic import BaseModel\n"
        "from sqlalchemy.ext.asyncio import AsyncSession\n"
        "router = APIRouter()\n"
        "class User(Base):\n"
        "    pass\n"
        "class UserOut(BaseModel):\n"
        "    id: int\n"
        "@router.get('/safe_rm/{uid}', response_model=UserOut)\n"
        "async def safe_rm(uid: int, session: Annotated[AsyncSession, Depends(get_db)]):\n"
        "    return await session.get(User, uid)\n"
        "@router.get('/safe_ret/{uid}')\n"
        "async def safe_ret(uid: int, session: Annotated[AsyncSession, Depends(get_db)]) -> UserOut:\n"
        "    return await session.get(User, uid)\n"
        "@router.get('/safe_dict')\n"
        "async def safe_dict(data: dict[str, int]) -> dict[str, int]:\n"
        "    return {'v': data.get('v', 0)}\n"
    )
    assert _run(source) == []
