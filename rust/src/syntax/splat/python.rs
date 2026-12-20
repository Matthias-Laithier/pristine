pub(crate) fn normalized_python_splat_bytes(bytes: &[u8]) -> Option<Vec<u8>> {
    let mut output: Option<Vec<u8>> = None;
    for start in 0..bytes.len() {
        if !starts_parenthesized_splat(bytes, start) {
            continue;
        }
        let Some(close) = closing_parenthesis(bytes, start + 1) else {
            continue;
        };
        let Some(inner) = bytes.get(start + 2..close) else {
            continue;
        };
        if !is_single_expression(inner) {
            continue;
        }
        let buffer = output.get_or_insert_with(|| bytes.to_vec());
        buffer[start + 1] = b' ';
        buffer[close] = b' ';
    }
    output
}

fn starts_parenthesized_splat(bytes: &[u8], start: usize) -> bool {
    let doubled = start.checked_sub(1).and_then(|index| bytes.get(index)) == Some(&b'*');
    if doubled || bytes.get(start) != Some(&b'*') || bytes.get(start + 1) != Some(&b'(') {
        return false;
    }
    bytes[..start]
        .iter()
        .rev()
        .find(|byte| !matches!(byte, b' ' | b'\t'))
        .is_some_and(|byte| matches!(byte, b',' | b'=' | b'(' | b'[' | b'{'))
}

fn closing_parenthesis(bytes: &[u8], open: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut index = open;
    loop {
        let byte = *bytes.get(index)?;
        if byte == b'\n' {
            return None;
        }
        if matches!(byte, b'\'' | b'"') {
            index = skip_string(bytes, index)?;
            continue;
        }
        depth = paren_depth(depth, byte);
        if depth == 0 {
            return Some(index);
        }
        index += 1;
    }
}

fn skip_string(bytes: &[u8], start: usize) -> Option<usize> {
    let quote = *bytes.get(start)?;
    let mut index = start + 1;
    while let Some(&byte) = bytes.get(index) {
        if byte == b'\\' {
            index += 2;
            continue;
        }
        index += 1;
        if byte == quote {
            return Some(index);
        }
    }
    None
}

fn paren_depth(depth: usize, byte: u8) -> usize {
    match byte {
        b'(' => depth + 1,
        b')' => depth.saturating_sub(1),
        _ => depth,
    }
}

fn is_single_expression(inner: &[u8]) -> bool {
    !inner.is_empty()
        && inner
            .iter()
            .try_fold(0usize, |depth, &byte| match byte {
                b'(' | b'[' | b'{' => Some(depth + 1),
                b')' | b']' | b'}' => Some(depth.saturating_sub(1)),
                b',' if depth == 0 => None,
                _ => Some(depth),
            })
            .is_some()
}
