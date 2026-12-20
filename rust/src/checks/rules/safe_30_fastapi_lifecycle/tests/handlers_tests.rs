use crate::checks::boundaries::backend::test_support::{Severity, lines, lines_and_severities, py, py_at};
use crate::checks::rules::safe_30_fastapi_lifecycle::lifecycle::check_fastapi_lifecycle as run;

const HTTP_EXCEPTION_RERAISE: &str = r#"from fastapi import APIRouter, HTTPException
router = APIRouter()
@router.get('/bad')
async def bad() -> dict[str, str]:
    try:
        raise HTTPException(status_code=404, detail='missing')
    except Exception:
        return {'error': 'oops'}
@router.get('/bare')
async def bare() -> dict[str, str]:
    try:
        raise HTTPException(status_code=400, detail='bad')
    except:
        return {'error': 'oops'}
@router.get('/good')
async def good() -> dict[str, str]:
    try:
        raise HTTPException(status_code=404, detail='missing')
    except HTTPException:
        raise
    except Exception:
        return {'error': 'oops'}
"#;

const LEGACY_DEFAULTS: &str = r#"from pathlib import Path as FsPath
from typing import Annotated
from fastapi import APIRouter, Body, Cookie, Depends, File, Form, Header, Path, Query
router = APIRouter()
def get_user(db=Depends(get_db), token: str = Header(...)) -> object:
    return db
@router.post('/items/{item_id}')
async def create_item(
    item_id: int = Path(...), q: str = Query(''), payload: dict[str, str] = Body(...),
    sid: str = Cookie(''), title: str = Form(''), raw: bytes = File(...),
    ok: Annotated[int, Query()] = 1, fs: FsPath = FsPath('.'),
) -> dict[str, int]:
    return {'id': item_id}
"#;

const ORM_RETURNS: &str = r#"from typing import Annotated, Any
from fastapi import APIRouter, Depends
from sqlalchemy import select
from sqlalchemy.ext.asyncio import AsyncSession
router = APIRouter()
class User(Base):
    pass
@router.get('/a/{uid}')
async def get_a(uid: int, session: Annotated[AsyncSession, Depends(get_db)]):
    return await session.get(User, uid)
@router.get('/b')
async def get_b(session: Annotated[AsyncSession, Depends(get_db)]) -> Any:
    res = await session.execute(select(User))
    return res.scalars().all()
@router.get('/c/{uid}')
async def get_c(uid: int, session: Annotated[AsyncSession, Depends(get_db)]) -> User:
    user = await session.scalar(select(User))
    return user
"#;

const ORM_SAFE_RETURNS: &str = r#"from typing import Annotated
from fastapi import APIRouter, Depends
from pydantic import BaseModel
from sqlalchemy.ext.asyncio import AsyncSession
router = APIRouter()
class User(Base):
    pass
class UserOut(BaseModel):
    id: int
@router.get('/safe_rm/{uid}', response_model=UserOut)
async def safe_rm(uid: int, session: Annotated[AsyncSession, Depends(get_db)]):
    return await session.get(User, uid)
@router.get('/safe_ret/{uid}')
async def safe_ret(uid: int, session: Annotated[AsyncSession, Depends(get_db)]) -> UserOut:
    return await session.get(User, uid)
"#;

const NO_CONTENT: &str = r#"from fastapi import APIRouter
router = APIRouter()
@router.get('/x', status_code=204)
def x():
    return {'x': 1}
@router.get('/y', status_code=204)
def y():
    return None
"#;

#[test]
fn safe_30_http_exception_reraise_order_is_preserved() {
    let findings = py(run, HTTP_EXCEPTION_RERAISE);
    assert_eq!(lines(&findings), [7, 13]);
    assert!(findings[0].message.contains("turns 4xx responses into 500s"));
}
#[test]
fn safe_30_legacy_defaults_include_non_route_depends_helpers() {
    assert_eq!(lines(&py(run, LEGACY_DEFAULTS)), [5, 5, 9, 9, 9, 10, 10, 10]);
}
#[test]
fn safe_30_orm_returns_require_unsafe_type_and_no_content_rejects_bodies() {
    let findings = py(run, ORM_RETURNS);
    assert_eq!(lines(&findings), [10, 14, 18]);
    assert!(
        findings
            .iter()
            .all(|finding| finding.message.contains("MissingGreenlet"))
    );
    assert!(py(run, ORM_SAFE_RETURNS).is_empty());
    assert_eq!(lines_and_severities(&py(run, NO_CONTENT)), [(5, Severity::Error)]);
    assert!(py_at(run, "tests/test_routes.py", NO_CONTENT).is_empty());
}
