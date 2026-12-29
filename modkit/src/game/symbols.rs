//! Looks up the game's functions, globals and struct layouts by name, using the debug symbols (PDB)
//! the game ships in `pdbs.zip`. The PDB matching the running executable is extracted into a cache
//! directory once (see `pdb`), then queried through Windows' DbgHelp.

use std::collections::HashMap;
use std::ffi::c_void;
use std::io;
use std::mem::size_of;
use std::path::Path;
use std::ptr;
use std::time::Instant;

use windows_sys::Win32::Foundation::{HANDLE, LocalFree};
use windows_sys::Win32::System::Diagnostics::Debug::{
    IMAGEHLP_MODULEW64, IMAGEHLP_SYMBOL_TYPE_INFO, SYMBOL_INFOW, SYMOPT_FAIL_CRITICAL_ERRORS,
    SYMOPT_IGNORE_NT_SYMPATH, SYMOPT_NO_PROMPTS, SYMOPT_UNDNAME, SymCleanup, SymEnumSymbolsW,
    SymFromNameW, SymGetModuleInfoW64, SymGetTypeFromNameW, SymGetTypeInfo, SymInitializeW,
    SymLoadModuleExW, SymPdb, SymSetOptions, SymSetScopeFromAddr, TI_FINDCHILDREN, TI_GET_BASETYPE,
    TI_GET_BITPOSITION, TI_GET_CHILDRENCOUNT, TI_GET_COUNT, TI_GET_LENGTH, TI_GET_OFFSET,
    TI_GET_SYMNAME, TI_GET_SYMTAG, TI_GET_TYPEID,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::core::BOOL;

use super::pdb::{self, CodeView};
use crate::problem::{Problem, ProblemKind};
use crate::{Result, log, module};

/// DbgHelp identifies sessions by a caller-chosen handle, which "need not be a process handle".
/// Using our own value keeps our session separate from the game's crash handler, which also uses
/// DbgHelp (with the real process handle).
const SESSION: HANDLE = 0x5051_4F4C as HANDLE;

/// DIA symbol tags (`SymTagEnum`) we care about.
const SYM_TAG_FUNCTION: u32 = 5;
/// Data: global variables and struct members.
const SYM_TAG_DATA: u32 = 7;
/// User-defined type: a struct, class or union.
const SYM_TAG_UDT: u32 = 11;
const SYM_TAG_FUNCTION_TYPE: u32 = 13;
const SYM_TAG_POINTER_TYPE: u32 = 14;
const SYM_TAG_ARRAY_TYPE: u32 = 15;
const SYM_TAG_BASE_TYPE: u32 = 16;
const SYM_TAG_TYPEDEF: u32 = 17;

/// An open DbgHelp session with the game's PDB loaded at the executable's actual base address, so
/// every address it returns is directly usable.
pub struct Symbols {
    base: u64,
}

#[derive(Clone, Copy)]
struct Found {
    address: u64,
    type_id: u32,
}

pub struct Field {
    pub offset: usize,
    /// The size of the field's type, in bytes.
    pub size: usize,
    /// The field's type, as C writes it, for error messages.
    pub type_name: String,
    /// For bitfields: the position of the lowest bit, and the number of bits.
    pub bits: Option<(u32, u64)>,
}

pub struct TypeLayout {
    pub name: String,
    pub size: usize,
    fields: HashMap<String, Field>,
    /// Why there's no such type, for a `missing` one.
    missing: Option<String>,
}

impl TypeLayout {
    /// Stands in for a type that couldn't be looked up, so that what else is wrong can still be
    /// found: looking up any of its fields fails with the same `error`.
    pub fn missing(name: &str, error: String) -> Self {
        TypeLayout {
            name: name.to_owned(),
            size: 0,
            fields: HashMap::new(),
            missing: Some(error),
        }
    }

    /// The whole struct, for error messages: its size, and each field's offset, type and size.
    pub fn describe(&self) -> String {
        let mut fields: Vec<_> = self.fields.iter().collect();
        fields.sort_by_key(|(name, field)| (field.offset, field.bits, *name));
        let fields: Vec<String> = fields
            .into_iter()
            .map(|(name, field)| {
                let bits = field.bits.map_or(String::new(), |(position, count)| {
                    format!(", {count} bits from bit {position}")
                });
                format!(
                    "{:#x} {name}: {} ({} bytes{bits})",
                    field.offset, field.type_name, field.size
                )
            })
            .collect();
        format!("{} bytes {{ {} }}", self.size, fields.join(", "))
    }

    pub fn offset(&self, field: &str) -> Result<usize> {
        let info = self.field(field)?;
        if info.bits.is_some() {
            return Err(format!("{}.{field} is unexpectedly a bitfield", self.name));
        }
        Ok(info.offset)
    }

    /// Byte offset of a field that is `size` bytes large. Fails if its size changed, which means its
    /// type did: reading or writing it as before would reach into the fields next to it.
    pub fn offset_sized(&self, field: &str, size: usize) -> Result<usize> {
        let offset = self.offset(field)?;
        let actual = self.field(field)?.size;
        if actual != size {
            return Err(format!(
                "{}.{field} is a {} of {actual} bytes, expected {size} bytes",
                self.name,
                self.field(field)?.type_name
            ));
        }
        Ok(offset)
    }

    /// Byte offset of a field read or written as a `T`, checking that it's as large as one.
    pub fn offset_of<T>(&self, field: &str) -> Result<usize> {
        self.offset_sized(field, size_of::<T>())
    }

    /// Byte offset and bit position of a one-bit bitfield.
    pub fn flag(&self, field: &str) -> Result<(usize, u32)> {
        let info = self.field(field)?;
        match info.bits {
            Some((position, 1)) => Ok((info.offset, position)),
            _ => Err(format!(
                "{}.{field} is no longer a one-bit flag, but a {} of {} bytes",
                self.name, info.type_name, info.size
            )),
        }
    }

    fn field(&self, field: &str) -> Result<&Field> {
        if let Some(error) = &self.missing {
            return Err(error.clone());
        }
        self.fields
            .get(field)
            .ok_or_else(|| format!("struct {} has no field `{field}`", self.name))
    }
}

/// Finds and loads the PDB matching the running game executable.
pub fn load(game_dir: &Path, cache_dir: &Path) -> std::result::Result<Symbols, Problem> {
    // SAFETY: A null name returns the handle of the executable, which stays loaded for the process
    // lifetime and is a mapped PE image.
    unsafe { load_for_image(GetModuleHandleW(ptr::null()) as usize, game_dir, cache_dir) }
}

/// The file name and ID of the PDB the running game executable was built with.
pub fn expected_pdb() -> Result<String> {
    // SAFETY: As in `load`.
    let (codeview, _) = unsafe { pdb::read_codeview(GetModuleHandleW(ptr::null()) as usize)? };
    Ok(format!("{} {}", codeview.pdb_name, codeview.id()))
}

/// Finds and loads the PDB matching the executable image mapped at `base`.
///
/// # Safety
///
/// `base` must point to a PE image mapped by the Windows loader, which stays mapped while the
/// returned `Symbols` is used.
pub unsafe fn load_for_image(
    base: usize,
    game_dir: &Path,
    cache_dir: &Path,
) -> std::result::Result<Symbols, Problem> {
    let started = Instant::now();
    // SAFETY: Forwarded from the caller.
    let (codeview, image_size) = unsafe { pdb::read_codeview(base) }
        .map_err(|error| Problem::new(ProblemKind::GameChanged, error))?;
    let symbols = pdb::open_cached(game_dir, cache_dir, &codeview, |path| {
        Symbols::open(path, base, image_size, &codeview)
    })?;
    log::info(&format!(
        "loaded the game's symbols in {:.0?}",
        started.elapsed()
    ));
    Ok(symbols)
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

/// A `SYMBOL_INFOW` followed by room for the symbol name, as DbgHelp expects.
#[repr(C)]
struct SymbolInfo {
    info: SYMBOL_INFOW,
    name: [u16; 256],
}

impl SymbolInfo {
    fn new() -> Box<Self> {
        // SAFETY: SYMBOL_INFOW and the name buffer are plain data, for which all-zero is valid.
        let mut symbol: Box<Self> = Box::new(unsafe { std::mem::zeroed() });
        symbol.info.SizeOfStruct = size_of::<SYMBOL_INFOW>() as u32;
        symbol.info.MaxNameLen = 256;
        symbol
    }
}

impl Symbols {
    fn open(
        pdb_path: &Path,
        base: usize,
        image_size: u32,
        codeview: &CodeView,
    ) -> std::result::Result<Self, Problem> {
        // Which DbgHelp it is matters: a program can come with its own, older one.
        let failed = |kind, what: &str| {
            let error = io::Error::last_os_error();
            let dbghelp = module::loaded("dbghelp.dll")
                .and_then(|module| module::path(module).ok())
                .map_or("dbghelp.dll".into(), |path| path.display().to_string());
            Problem::new(kind, format!("{what}: {error} (using {dbghelp})"))
        };
        // Search only the PDB's own directory. With no search path, DbgHelp would also use
        // `_NT_SYMBOL_PATH`, which on a developer's PC often names a symbol server, so it could go
        // online. The mod never should.
        let search_path = wide(&pdb_path.parent().unwrap_or(pdb_path).to_string_lossy());
        // SAFETY: Plain DbgHelp calls with valid, NUL-terminated arguments. The session is closed in Drop.
        unsafe {
            SymSetOptions(
                SYMOPT_UNDNAME
                    | SYMOPT_FAIL_CRITICAL_ERRORS
                    | SYMOPT_NO_PROMPTS
                    | SYMOPT_IGNORE_NT_SYMPATH,
            );
            if SymInitializeW(SESSION, search_path.as_ptr(), 0) == 0 {
                return Err(failed(ProblemKind::Unexpected, "SymInitializeW failed"));
            }
            let symbols = Symbols { base: base as u64 };
            let path = wide(&pdb_path.to_string_lossy());
            let loaded = SymLoadModuleExW(
                SESSION,
                ptr::null_mut(),
                path.as_ptr(),
                ptr::null(),
                base as u64,
                image_size,
                ptr::null(),
                0,
            );
            if loaded == 0 {
                return Err(failed(
                    ProblemKind::Unexpected,
                    &format!("DbgHelp could not load {}", pdb_path.display()),
                ));
            }

            let mut module: IMAGEHLP_MODULEW64 = std::mem::zeroed();
            module.SizeOfStruct = size_of::<IMAGEHLP_MODULEW64>() as u32;
            if SymGetModuleInfoW64(SESSION, base as u64, &mut module) == 0 {
                return Err(failed(
                    ProblemKind::Unexpected,
                    "SymGetModuleInfoW64 failed",
                ));
            }
            if module.SymType != SymPdb {
                return Err(Problem::new(
                    ProblemKind::Unexpected,
                    format!(
                        "DbgHelp found no symbols in {} (symbol type {})",
                        pdb_path.display(),
                        module.SymType
                    ),
                ));
            }
            let found = CodeView {
                guid: std::mem::transmute::<windows_sys::core::GUID, [u8; 16]>(module.PdbSig70),
                age: module.PdbAge,
                pdb_name: codeview.pdb_name.clone(),
            };
            if found.id() != codeview.id() {
                return Err(Problem::new(
                    ProblemKind::SymbolsMismatched,
                    format!(
                        "{} is {}, but the running game executable was built with {}",
                        pdb_path.display(),
                        found.id(),
                        codeview.id()
                    ),
                ));
            }
            Ok(symbols)
        }
    }

    /// Address of a global function or variable.
    pub fn address(&self, name: &str) -> Result<usize> {
        Ok(self.find_global(name)?.address as usize)
    }

    /// Address of the global function `name` whose type is `signature`, written as
    /// `return_type (type, type)`, e.g. `void (render_context*, int)`. Calling or hooking a function
    /// whose parameters changed would crash the game, so they all have to match, except that `void*`
    /// stands for any pointer: use it for those only passed along. This also tells C++ overloads,
    /// which share a name, apart (`address` would pick one of them arbitrarily).
    pub fn function(&self, name: &str, signature: &str) -> Result<usize> {
        let mut found = self
            .enumerate(self.base, name, Some(SYM_TAG_FUNCTION))
            .ok_or_else(|| format!("cannot enumerate the functions named `{name}`"))?;
        found.sort_by_key(|found| found.address);
        found.dedup_by_key(|found| found.address);
        let signatures: Vec<String> = found
            .iter()
            .map(|found| self.describe_type(found.type_id))
            .collect();
        let mut matching = found
            .iter()
            .zip(&signatures)
            .filter(|(_, actual)| signature_matches(signature, actual));
        match (matching.next(), matching.next()) {
            (Some((found, _)), None) => {
                self.check_address(name, found.address)?;
                Ok(found.address as usize)
            }
            (Some(_), Some(_)) => Err(format!(
                "several functions `{name}` have the signature `{signature}`"
            )),
            (None, _) if found.is_empty() => Err(format!("function `{name}` not found")),
            (None, _) => Err(format!(
                "function `{name}` has a different signature:\nexpected {signature}\nfound    {}",
                signatures.join("\nand      ")
            )),
        }
    }

    /// A type as C writes it, e.g. `cell_pickup*` or `void (int, real_2)`.
    fn describe_type(&self, type_id: u32) -> String {
        self.describe_type_within(type_id, 8)
            .unwrap_or_else(|| "unknown type".to_owned())
    }

    /// `depth` is how many types it may be made of, one inside the other.
    fn describe_type_within(&self, type_id: u32, depth: u32) -> Option<String> {
        let depth = depth.checked_sub(1)?;
        let inner = |request| {
            let mut inner = 0u32;
            self.type_info(type_id, request, &mut inner)?;
            Some(inner)
        };
        let named_inner = || self.describe_type_within(inner(TI_GET_TYPEID)?, depth);
        match inner(TI_GET_SYMTAG)? {
            SYM_TAG_POINTER_TYPE => Some(format!("{}*", named_inner()?)),
            SYM_TAG_ARRAY_TYPE => Some(format!("{}[{}]", named_inner()?, inner(TI_GET_COUNT)?)),
            SYM_TAG_BASE_TYPE => {
                let size = self.type_length(type_id).unwrap_or(0);
                Some(base_type_name(inner(TI_GET_BASETYPE)?, size))
            }
            SYM_TAG_FUNCTION_TYPE => {
                // A function type's children are its parameters, which each have a type.
                let mut params = Vec::new();
                for param in self.children(type_id)? {
                    let mut param_type = 0u32;
                    self.type_info(param, TI_GET_TYPEID, &mut param_type)?;
                    params.push(self.describe_type_within(param_type, depth)?);
                }
                Some(format!("{} ({})", named_inner()?, params.join(", ")))
            }
            // Structs, enums and typedefs have a name.
            _ => self.type_name(type_id),
        }
    }

    /// The parts of a type: a struct's members, or a function type's parameters.
    fn children(&self, type_id: u32) -> Option<Vec<u32>> {
        let mut count = 0u32;
        self.type_info(type_id, TI_GET_CHILDRENCOUNT, &mut count)?;
        if count == 0 {
            return Some(Vec::new());
        }
        // TI_FINDCHILDREN_PARAMS is { Count, Start, ChildId[Count] }.
        let mut children = vec![0u32; 2 + count as usize];
        children[0] = count;
        self.type_info(type_id, TI_FINDCHILDREN, children.as_mut_ptr())?;
        Some(children.split_off(2))
    }

    /// Size of a global variable, in bytes.
    pub fn variable_size(&self, name: &str) -> Result<usize> {
        self.type_length(self.find_global(name)?.type_id)
    }

    /// The text a global `char*` points at, if that's a string constant in the game's executable: one
    /// that isn't set yet, or was allocated, may not be valid.
    pub fn text(&self, name: &str) -> Option<String> {
        /// Longer than any the mod is after: whatever has no end by then isn't text.
        const MAX_LENGTH: usize = 128;
        let variable = self.find_global(name).ok()?;
        if self.type_length(variable.type_id).ok()? != size_of::<usize>() {
            return None;
        }
        // SAFETY: A pointer-sized global of the game.
        let text: usize = unsafe { ptr::read_unaligned(variable.address as *const usize) };
        let in_game = |address| {
            module::containing(address).is_some_and(|module| module as usize as u64 == self.base)
        };
        if !in_game(text) || !in_game(text + MAX_LENGTH) {
            return None;
        }
        // SAFETY: Inside the game's image, which is mapped as a whole.
        let bytes = unsafe { std::slice::from_raw_parts(text as *const u8, MAX_LENGTH) };
        let text = std::ffi::CStr::from_bytes_until_nul(bytes).ok()?;
        Some(text.to_string_lossy().into_owned())
    }

    /// Address and size of a `static` variable declared inside `function`.
    pub fn function_static(&self, function: &str, name: &str) -> Result<(usize, usize)> {
        let function_address = self.find_global(function)?.address;
        // SAFETY: A plain DbgHelp call on our session.
        let scoped = unsafe { SymSetScopeFromAddr(SESSION, function_address) } != 0;
        // A zero module base enumerates the symbols of the scope set just before.
        let mut found = scoped
            .then(|| self.enumerate(0, name, None))
            .flatten()
            .ok_or_else(|| format!("cannot enumerate the variables of `{function}`"))?;
        found.dedup_by_key(|found| found.address);
        let found = match found[..] {
            [found] => found,
            [] => return Err(format!("`{function}` has no static variable `{name}`")),
            _ => {
                return Err(format!(
                    "`{function}` has several static variables named `{name}`"
                ));
            }
        };
        self.check_address(name, found.address)?;
        Ok((found.address as usize, self.type_length(found.type_id)?))
    }

    /// The symbols named `name` that have an address (locals don't; globals and statics do), and the
    /// symbol tag `tag` if one is given. Searches the module at base address `module`, or with 0, the
    /// scope set with `SymSetScopeFromAddr`. `None` if DbgHelp can't enumerate them.
    fn enumerate(&self, module: u64, name: &str, tag: Option<u32>) -> Option<Vec<Found>> {
        struct Search<'a> {
            name: &'a str,
            tag: Option<u32>,
            found: Vec<Found>,
        }
        unsafe extern "system" fn collect(
            info: *const SYMBOL_INFOW,
            _size: u32,
            context: *const c_void,
        ) -> BOOL {
            // SAFETY: DbgHelp passes a valid symbol whose name is `NameLen` characters long, and the
            // context is the `Search` passed to `SymEnumSymbolsW` below, which outlives the enumeration.
            unsafe {
                let info = &*info;
                let search = &mut *(context as *mut Search);
                let symbol_name =
                    std::slice::from_raw_parts(info.Name.as_ptr(), info.NameLen as usize);
                let symbol_name = String::from_utf16_lossy(symbol_name);
                if symbol_name.trim_end_matches('\0') == search.name
                    && info.Address != 0
                    && search.tag.is_none_or(|tag| info.Tag == tag)
                {
                    search.found.push(Found {
                        address: info.Address,
                        type_id: info.TypeIndex,
                    });
                }
            }
            1
        }

        let mut search = Search {
            name,
            tag,
            found: Vec::new(),
        };
        let wide_name = wide(name);
        // SAFETY: The callback matches DbgHelp's signature and only uses the context we pass here.
        let ok = unsafe {
            SymEnumSymbolsW(
                SESSION,
                module,
                wide_name.as_ptr(),
                Some(collect),
                &mut search as *mut Search as *const c_void,
            ) != 0
        };
        ok.then_some(search.found)
    }

    fn find_global(&self, name: &str) -> Result<Found> {
        let mut symbol = SymbolInfo::new();
        let wide_name = wide(name);
        // SAFETY: `symbol` is a correctly sized SYMBOL_INFOW with room for the name.
        if unsafe { SymFromNameW(SESSION, wide_name.as_ptr(), &mut symbol.info) } == 0 {
            return Err(format!("symbol `{name}` not found"));
        }
        let info = &symbol.info;
        if info.Tag != SYM_TAG_FUNCTION && info.Tag != SYM_TAG_DATA {
            return Err(format!(
                "symbol `{name}` is not a function or variable (tag {})",
                info.Tag
            ));
        }
        self.check_address(name, info.Address)?;
        Ok(Found {
            address: info.Address,
            type_id: info.TypeIndex,
        })
    }

    fn check_address(&self, name: &str, address: u64) -> Result<()> {
        if address < self.base {
            return Err(format!(
                "symbol `{name}` has an unexpected address {address:#x}"
            ));
        }
        Ok(())
    }

    /// Size and data members of a struct.
    pub fn layout(&self, type_name: &str) -> Result<TypeLayout> {
        let mut symbol = SymbolInfo::new();
        let wide_name = wide(type_name);
        // SAFETY: As in `address`.
        if unsafe { SymGetTypeFromNameW(SESSION, self.base, wide_name.as_ptr(), &mut symbol.info) }
            == 0
        {
            return Err(format!("type `{type_name}` not found"));
        }
        let type_id = self.resolve_typedefs(symbol.info.TypeIndex, type_name)?;
        let size = self.type_length(type_id)?;

        let children = self
            .children(type_id)
            .ok_or_else(|| format!("cannot enumerate members of `{type_name}`"))?;

        let mut fields = HashMap::new();
        for child in children {
            let mut tag = 0u32;
            if self.type_info(child, TI_GET_SYMTAG, &mut tag).is_none() || tag != SYM_TAG_DATA {
                continue;
            }
            let mut offset = 0u32;
            let Some(name) = self.type_name(child) else {
                continue;
            };
            if self.type_info(child, TI_GET_OFFSET, &mut offset).is_none() {
                continue;
            }
            let mut position = 0u32;
            let bits = match self.type_info(child, TI_GET_BITPOSITION, &mut position) {
                // A bitfield member's length is its number of bits.
                Some(()) => Some((position, self.type_length(child)? as u64)),
                None => None,
            };
            let mut field_type = 0u32;
            let (size, type_name) = match self.type_info(child, TI_GET_TYPEID, &mut field_type) {
                Some(()) => (
                    self.type_length(field_type)?,
                    self.describe_type(field_type),
                ),
                // Unknown: no size check can pass.
                None => (0, "unknown type".to_owned()),
            };
            fields.insert(
                name,
                Field {
                    offset: offset as usize,
                    size,
                    type_name,
                    bits,
                },
            );
        }
        Ok(TypeLayout {
            name: type_name.to_owned(),
            size,
            fields,
            missing: None,
        })
    }

    /// C code declares most structs as `typedef struct name {...} name;`, so a name can resolve to a
    /// typedef. Follows typedefs to the struct (user-defined type) they name.
    fn resolve_typedefs(&self, mut type_id: u32, type_name: &str) -> Result<u32> {
        for _ in 0..8 {
            let mut tag = 0u32;
            self.type_info(type_id, TI_GET_SYMTAG, &mut tag)
                .ok_or_else(|| format!("cannot get the kind of type `{type_name}`"))?;
            match tag {
                SYM_TAG_UDT => return Ok(type_id),
                SYM_TAG_TYPEDEF => {
                    self.type_info(type_id, TI_GET_TYPEID, &mut type_id)
                        .ok_or_else(|| format!("cannot follow typedef `{type_name}`"))?;
                }
                _ => return Err(format!("`{type_name}` is not a struct (symbol tag {tag})")),
            }
        }
        Err(format!("typedef chain for `{type_name}` is too deep"))
    }

    fn type_length(&self, type_id: u32) -> Result<usize> {
        let mut length = 0u64;
        self.type_info(type_id, TI_GET_LENGTH, &mut length)
            .ok_or("cannot get type size")?;
        Ok(length as usize)
    }

    fn type_name(&self, type_id: u32) -> Option<String> {
        let mut name: *mut u16 = ptr::null_mut();
        self.type_info(type_id, TI_GET_SYMNAME, &mut name)?;
        if name.is_null() {
            return None;
        }
        // SAFETY: DbgHelp returns a NUL-terminated string allocated with LocalAlloc, which we free.
        unsafe {
            let len = (0..).take_while(|&i| *name.add(i) != 0).count();
            let result = String::from_utf16_lossy(std::slice::from_raw_parts(name, len));
            LocalFree(name.cast());
            Some(result)
        }
    }

    fn type_info<T>(
        &self,
        type_id: u32,
        request: IMAGEHLP_SYMBOL_TYPE_INFO,
        out: *mut T,
    ) -> Option<()> {
        // SAFETY: Every call site passes an output buffer of the type DbgHelp documents for `request`.
        let ok =
            unsafe { SymGetTypeInfo(SESSION, self.base, type_id, request, out as *mut c_void) };
        (ok != 0).then_some(())
    }
}

/// Whether a function of type `actual` can be called as one of type `expected`: they're the same,
/// except that `void*` in `expected` stands for any pointer.
fn signature_matches(expected: &str, actual: &str) -> bool {
    fn parts(signature: &str) -> Option<(&str, Vec<&str>)> {
        let (returns, params) = signature.split_once(" (")?;
        let params = params.strip_suffix(')')?;
        let params = if params.is_empty() {
            Vec::new()
        } else {
            params.split(", ").collect()
        };
        Some((returns, params))
    }
    let same = |expected: &str, actual: &str| {
        expected == actual || (expected == "void*" && actual.ends_with('*'))
    };
    let (Some((expected_returns, expected)), Some((returns, actual))) =
        (parts(expected), parts(actual))
    else {
        return false;
    };
    same(expected_returns, returns)
        && expected.len() == actual.len()
        && expected
            .iter()
            .zip(actual)
            .all(|(expected, actual)| same(expected, actual))
}

/// The C name of a basic type, from its kind (`BasicType` in DIA) and size in bytes.
fn base_type_name(kind: u32, size: usize) -> String {
    match (kind, size) {
        (1, _) => "void".to_owned(),
        (2, 1) => "char".to_owned(),
        (6 | 13, 4) => "int".to_owned(),
        (7 | 14, 4) => "unsigned int".to_owned(),
        (8, 4) => "float".to_owned(),
        (8, 8) => "double".to_owned(),
        (10, 1) => "bool".to_owned(),
        (6 | 13, _) => format!("int{}", size * 8),
        (7 | 14, _) => format!("uint{}", size * 8),
        _ => format!("basic type {kind} of {size} bytes"),
    }
}

impl Drop for Symbols {
    fn drop(&mut self) {
        // SAFETY: Closes the session opened in `open`.
        unsafe { SymCleanup(SESSION) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout() -> TypeLayout {
        let field = |offset, size, bits| Field {
            offset,
            size,
            type_name: "int".into(),
            bits,
        };
        TypeLayout {
            name: "thing".into(),
            size: 16,
            fields: HashMap::from([
                ("count".to_owned(), field(4, 4, None)),
                ("on".to_owned(), field(8, 4, Some((3, 1)))),
                ("mode".to_owned(), field(8, 4, Some((4, 2)))),
            ]),
            missing: None,
        }
    }

    #[test]
    fn fields_are_found_with_the_size_they_are_used_as() {
        let layout = layout();
        assert_eq!(layout.offset("count"), Ok(4));
        assert_eq!(layout.offset_sized("count", 4), Ok(4));
        assert_eq!(layout.offset_of::<i32>("count"), Ok(4));
        assert!(layout.offset_of::<u64>("count").is_err());
        assert!(layout.offset_of::<u16>("count").is_err());
        assert!(layout.offset("missing").is_err());
        assert!(layout.offset("on").is_err(), "a bitfield");
    }

    #[test]
    fn flags_are_one_bit_bitfields() {
        let layout = layout();
        assert_eq!(layout.flag("on"), Ok((8, 3)));
        assert!(layout.flag("mode").is_err(), "two bits");
        assert!(layout.flag("count").is_err(), "not a bitfield");
        assert!(layout.flag("missing").is_err());
    }

    #[test]
    fn a_missing_types_fields_fail_with_why_its_missing() {
        let missing = TypeLayout::missing("thing", "type `thing` not found".into());
        let error = Err("type `thing` not found".to_owned());
        assert_eq!(missing.offset("count"), error);
        assert_eq!(missing.flag("on").map(|_| 0), error);
    }

    #[test]
    fn layouts_are_described_in_memory_order() {
        assert_eq!(
            layout().describe(),
            "16 bytes { 0x4 count: int (4 bytes), 0x8 on: int (4 bytes, 1 bits from bit 3), \
             0x8 mode: int (4 bytes, 2 bits from bit 4) }"
        );
    }

    #[test]
    fn signatures_must_match_except_for_any_pointer() {
        let actual = "void (map_t*, real_2, bool)";
        assert!(signature_matches(actual, actual));
        assert!(signature_matches("void (void*, real_2, bool)", actual));
        for changed in [
            "void (map_t*, real_2)",
            "void (map_t*, real_2, bool, int)",
            "void (map_t*, real_3, bool)",
            "void (world*, real_2, bool)",
            "void (map_t*, void*, bool)",
            "int (map_t*, real_2, bool)",
            "void ()",
            "unknown type",
        ] {
            assert!(!signature_matches(changed, actual), "{changed}");
        }
        assert!(signature_matches("void ()", "void ()"));
        assert!(!signature_matches("void ()", "void (int)"));
        assert!(!signature_matches("unknown type", "unknown type"));
    }

    #[test]
    fn basic_types_are_named_as_in_c() {
        let names = [
            (1, 0),
            (2, 1),
            (6, 4),
            (13, 4),
            (7, 4),
            (8, 4),
            (8, 8),
            (10, 1),
            (6, 8),
        ]
        .map(|(kind, size)| base_type_name(kind, size));
        let expected = [
            "void",
            "char",
            "int",
            "int",
            "unsigned int",
            "float",
            "double",
            "bool",
            "int64",
        ];
        assert_eq!(names, expected);
    }

    #[test]
    fn names_are_passed_nul_terminated() {
        assert_eq!(wide("ab"), [u16::from(b'a'), u16::from(b'b'), 0]);
    }
}
