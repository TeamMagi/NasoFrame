//! Dış dosya erişimini ORT çağrısından önce engelleyen sınırlı protobuf taraması.
// Alan numaraları: https://github.com/onnx/onnx/blob/v1.20.1/onnx/onnx.proto
// Bu bir ONNX doğrulayıcı değildir; anlamsal doğrulama ORT'ye aittir.
use crate::Error;

#[derive(Clone, Copy)]
enum Message {
    Model,
    Graph,
    Node,
    Attribute,
    Tensor,
    Sparse,
    Training,
    Function,
}

pub(crate) fn check_self_contained(bytes: &[u8]) -> Result<(), Error> {
    scan(bytes, Message::Model, 0)
}

fn scan(mut bytes: &[u8], kind: Message, depth: usize) -> Result<(), Error> {
    use Message::*;
    if depth > 64 {
        return Err(Error::Incompatible);
    }
    while !bytes.is_empty() {
        let tag = varint(&mut bytes)?;
        let field = tag >> 3;
        let wire = tag & 7;
        if field == 0 || field > 0x1fff_ffff {
            return Err(Error::Incompatible);
        }
        let mut number = 0;
        let data = match wire {
            0 => {
                number = varint(&mut bytes)?;
                &[][..]
            }
            1 => take(&mut bytes, 8)?,
            2 => {
                let len = usize::try_from(varint(&mut bytes)?).map_err(|_| Error::Incompatible)?;
                take(&mut bytes, len)?
            }
            5 => take(&mut bytes, 4)?,
            _ => return Err(Error::Incompatible),
        };
        if matches!(kind, Tensor) && (field == 13 || (field == 14 && (wire != 0 || number != 0))) {
            return Err(Error::Incompatible);
        }
        let child = match (kind, field) {
            (Model, 7) | (Training, 1 | 2) | (Attribute, 6 | 11) => Some(Graph),
            (Model, 20) => Some(Training),
            (Model, 25) => Some(Function),
            (Graph, 1) | (Function, 7) => Some(Node),
            (Graph, 5) | (Attribute, 5 | 10) | (Sparse, 1 | 2) => Some(Tensor),
            (Graph, 15) | (Attribute, 22 | 23) => Some(Sparse),
            (Node, 5) | (Function, 11) => Some(Attribute),
            _ => None,
        };
        if let Some(child) = child {
            if wire != 2 {
                return Err(Error::Incompatible);
            }
            scan(data, child, depth + 1)?;
        }
    }
    Ok(())
}

fn take<'a>(bytes: &mut &'a [u8], len: usize) -> Result<&'a [u8], Error> {
    let (head, tail) = bytes.split_at_checked(len).ok_or(Error::Incompatible)?;
    *bytes = tail;
    Ok(head)
}

fn varint(bytes: &mut &[u8]) -> Result<u64, Error> {
    let mut result = 0;
    for shift in (0..70).step_by(7) {
        let byte = take(bytes, 1)?[0];
        if shift == 63 && byte > 1 {
            return Err(Error::Incompatible);
        }
        result |= u64::from(byte & 127) << shift;
        if byte & 128 == 0 {
            return Ok(result);
        }
    }
    Err(Error::Incompatible)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dis_veri_ve_bozuk_protobuf_reddedilir() {
        // Model.graph.initializer.data_location=EXTERNAL.
        assert!(check_self_contained(&[58, 4, 42, 2, 112, 1]).is_err());
        // Model.graph.initializer.external_data (boş olsa bile).
        assert!(check_self_contained(&[58, 4, 42, 2, 106, 0]).is_err());
        assert!(check_self_contained(&[58, 10]).is_err());
        assert!(check_self_contained(&[0]).is_err());
        assert!(check_self_contained(&[8, 128]).is_err());
    }

    #[test]
    fn derinlik_ve_varint_tasmasi_reddedilir() {
        assert!(check_self_contained(&[255; 11]).is_err());
        let mut graph = Vec::new();
        // Her katman Graph.node.attribute.g üzerinden yeni grafiğe iner.
        fn field(tag: u8, data: &[u8]) -> Vec<u8> {
            let mut result = vec![tag];
            let mut len = data.len();
            while len >= 128 {
                result.push((len as u8 & 127) | 128);
                len >>= 7;
            }
            result.push(len as u8);
            result.extend_from_slice(data);
            result
        }
        for _ in 0..30 {
            graph = field(10, &field(42, &field(50, &graph)));
        }
        assert!(check_self_contained(&field(58, &graph)).is_err());
    }
}
