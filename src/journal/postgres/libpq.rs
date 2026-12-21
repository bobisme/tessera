//! Synchronous, owned libpq handles. Result buffers remain valid until clear.

use super::super::Error;
use std::ffi::{CStr, CString, c_char, c_int, c_uint, c_void};
use std::ptr::{self, NonNull};

#[link(name = "pq")]
unsafe extern "C" {
    fn PQconnectdbParams(
        keywords: *const *const c_char,
        values: *const *const c_char,
        expand_dbname: c_int,
    ) -> *mut c_void;
    fn PQstatus(conn: *const c_void) -> c_int;
    fn PQfinish(conn: *mut c_void);
    fn PQexecParams(
        conn: *mut c_void,
        command: *const c_char,
        count: c_int,
        types: *const c_uint,
        values: *const *const c_char,
        lengths: *const c_int,
        formats: *const c_int,
        result_format: c_int,
    ) -> *mut c_void;
    fn PQclear(result: *mut c_void);
    fn PQresultStatus(result: *const c_void) -> c_int;
    fn PQresultErrorField(result: *const c_void, field: c_int) -> *const c_char;
    fn PQcmdStatus(result: *mut c_void) -> *const c_char;
    fn PQcmdTuples(result: *mut c_void) -> *const c_char;
    fn PQntuples(result: *const c_void) -> c_int;
    fn PQnfields(result: *const c_void) -> c_int;
    fn PQgetisnull(result: *const c_void, row: c_int, col: c_int) -> c_int;
    fn PQgetvalue(result: *const c_void, row: c_int, col: c_int) -> *const c_char;
}

const CONNECTION_OK: c_int = 0;
const PGRES_COMMAND_OK: c_int = 1;
const PGRES_TUPLES_OK: c_int = 2;
const BYTEA_OID: c_uint = 17;
const INT8_OID: c_uint = 20;

pub(super) struct Connection(NonNull<c_void>);

/// Values sent separately from the SQL text. Text and null types are inferred
/// from SQL context; use `$1::text`, for example, when needed.
#[derive(Clone, Copy, Debug)]
pub enum SqlParam<'a> {
    Text(&'a str),
    Bytes(&'a [u8]),
    I64(i64),
    Null,
}

/// Result of one PostgreSQL statement, buffered by libpq in text format.
pub struct SqlRows(NonNull<c_void>);

fn protocol_error() -> Error {
    Error::Postgres { sqlstate: None }
}

impl Connection {
    pub(super) fn connect(conninfo: &str) -> Result<Self, Error> {
        if conninfo.is_empty() {
            return Err(Error::InvalidInput(
                "PostgreSQL connection info is required",
            ));
        }
        let conninfo = c_string(conninfo)?;
        let keys = [
            c"dbname".as_ptr(),
            c"connect_timeout".as_ptr(),
            c"client_encoding".as_ptr(),
            ptr::null(),
        ];
        let values = [
            conninfo.as_ptr(),
            c"5".as_ptr(),
            c"UTF8".as_ptr(),
            ptr::null(),
        ];
        // SAFETY: both arrays are null terminated and borrow live C strings.
        let conn = unsafe { PQconnectdbParams(keys.as_ptr(), values.as_ptr(), 1) };
        let conn = Self(NonNull::new(conn).ok_or_else(protocol_error)?);
        // SAFETY: conn owns a live PGconn, even when connection failed.
        if unsafe { PQstatus(conn.0.as_ptr()) } != CONNECTION_OK {
            return Err(protocol_error());
        }
        Ok(conn)
    }

    pub(super) fn query(&mut self, sql: &str, params: &[SqlParam<'_>]) -> Result<SqlRows, Error> {
        let sql = c_string(sql)?;
        let count = c_int::try_from(params.len())
            .map_err(|_| Error::InvalidInput("too many SQL parameters"))?;
        let mut texts = Vec::new();
        let mut types = Vec::with_capacity(params.len());
        let mut values = Vec::with_capacity(params.len());
        let mut lengths = Vec::with_capacity(params.len());
        let mut formats = Vec::with_capacity(params.len());
        for param in params {
            let (oid, value, length, format) = match param {
                SqlParam::Text(text) => {
                    texts.push(c_string(text)?);
                    (0, texts.last().unwrap().as_ptr(), 0, 0)
                }
                SqlParam::I64(number) => {
                    texts.push(c_string(&number.to_string())?);
                    (INT8_OID, texts.last().unwrap().as_ptr(), 0, 0)
                }
                SqlParam::Bytes(bytes) => {
                    let len = c_int::try_from(bytes.len())
                        .map_err(|_| Error::InvalidInput("SQL byte parameter too large"))?;
                    (BYTEA_OID, bytes.as_ptr().cast(), len, 1)
                }
                SqlParam::Null => (0, ptr::null(), 0, 0),
            };
            types.push(oid);
            values.push(value);
            lengths.push(length);
            formats.push(format);
        }
        // SAFETY: SQL and text values are terminated, binary values have
        // explicit lengths, and all referenced buffers outlive this call.
        let raw = unsafe {
            PQexecParams(
                self.0.as_ptr(),
                sql.as_ptr(),
                count,
                types.as_ptr(),
                values.as_ptr(),
                lengths.as_ptr(),
                formats.as_ptr(),
                0,
            )
        };
        let result = SqlRows(NonNull::new(raw).ok_or_else(protocol_error)?);
        // SAFETY: result owns a live PGresult.
        match unsafe { PQresultStatus(result.0.as_ptr()) } {
            PGRES_COMMAND_OK | PGRES_TUPLES_OK => Ok(result),
            _ => {
                // Only return SQLSTATE; server error text can include input values.
                let code = unsafe { PQresultErrorField(result.0.as_ptr(), b'C'.into()) };
                let sqlstate = if code.is_null() {
                    None
                } else {
                    Some(
                        unsafe { CStr::from_ptr(code) }
                            .to_string_lossy()
                            .into_owned(),
                    )
                };
                Err(Error::Postgres { sqlstate })
            }
        }
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        // SAFETY: this is the sole owner of the PGconn.
        unsafe { PQfinish(self.0.as_ptr()) }
    }
}

impl SqlRows {
    pub fn len(&self) -> usize {
        // SAFETY: self owns a live PGresult; tuple counts are nonnegative.
        unsafe { PQntuples(self.0.as_ptr()) as usize }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Number of rows reported by an INSERT, UPDATE, or DELETE.
    pub fn affected(&self) -> Result<u64, Error> {
        // SAFETY: libpq returns an owned, NUL-terminated string (possibly empty).
        let count = unsafe { CStr::from_ptr(PQcmdTuples(self.0.as_ptr())) };
        count
            .to_str()
            .ok()
            .and_then(|s| s.parse().ok())
            .ok_or_else(protocol_error)
    }

    pub(super) fn committed(&self) -> bool {
        // SAFETY: libpq returns a NUL-terminated command tag owned by self.
        unsafe { CStr::from_ptr(PQcmdStatus(self.0.as_ptr())) == c"COMMIT" }
    }

    pub fn text(&self, row: usize, col: usize) -> Result<Option<&str>, Error> {
        let result = self.0.as_ptr();
        // SAFETY: the result is live; check both indices before accessing a value.
        unsafe {
            if row >= self.len() || col >= PQnfields(result) as usize {
                return Err(Error::InvalidInput("SQL result index out of bounds"));
            }
            let (row, col) = (row as c_int, col as c_int);
            if PQgetisnull(result, row, col) != 0 {
                return Ok(None);
            }
            CStr::from_ptr(PQgetvalue(result, row, col))
                .to_str()
                .map(Some)
                .map_err(|_| Error::Corrupt("invalid UTF-8 SQL result"))
        }
    }

    pub(super) fn required(&self, row: usize, col: usize) -> Result<&str, Error> {
        self.text(row, col)?
            .ok_or(Error::Corrupt("unexpected SQL NULL"))
    }

    pub(super) fn number(&self, row: usize, col: usize) -> Result<i64, Error> {
        self.required(row, col)?
            .parse()
            .map_err(|_| Error::Corrupt("invalid journal revision or ordinal"))
    }

    pub(super) fn bytes(&self, row: usize, col: usize) -> Result<Vec<u8>, Error> {
        let encoded = self.required(row, col)?;
        let (digits, remainder) = encoded.as_bytes().as_chunks::<2>();
        if !remainder.is_empty() {
            return Err(Error::Corrupt("invalid encoded bytea"));
        }
        digits
            .iter()
            .map(|pair| {
                let high = (pair[0] as char).to_digit(16);
                let low = (pair[1] as char).to_digit(16);
                high.zip(low)
                    .map(|(high, low)| (high * 16 + low) as u8)
                    .ok_or(Error::Corrupt("invalid encoded bytea"))
            })
            .collect()
    }
}

impl Drop for SqlRows {
    fn drop(&mut self) {
        // SAFETY: this is the sole owner of the PGresult.
        unsafe { PQclear(self.0.as_ptr()) }
    }
}

fn c_string(text: &str) -> Result<CString, Error> {
    CString::new(text).map_err(|_| Error::InvalidInput("NUL in PostgreSQL text"))
}
