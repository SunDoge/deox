//! Use handles instead of casting untrusted integer IDs to Rust pointers.
//! Keep the registry unborrowed while invoking SDK code and destructors.
use crate::__private::{Checked, Invalid};
use std::{
    any::Any,
    cell::RefCell,
    collections::HashMap,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

thread_local! {
    static TABLE: RefCell<HashMap<u64, Rc<dyn Any>>> = RefCell::new(HashMap::new());
}
static NEXT: AtomicU64 = AtomicU64::new(1);

pub fn insert<T: 'static>(value: T) -> u64 {
    let id = NEXT
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |v| v.checked_add(1))
        .expect("Deox handle space exhausted");
    TABLE.with_borrow_mut(|table| table.insert(id, Rc::new(RefCell::new(value))));
    id
}

pub fn get<T: 'static>(id: u64) -> Checked<Rc<RefCell<T>>> {
    TABLE
        .with_borrow(|table| table.get(&id).cloned())
        .ok_or(Invalid)?
        .downcast::<RefCell<T>>()
        .map_err(|_| Invalid)
}

fn remove<T: 'static>(id: u64, unique: bool) -> Checked<Rc<RefCell<T>>> {
    let erased = TABLE
        .with_borrow_mut(|table| {
            let entry = table.get(&id)?;
            if !entry.is::<RefCell<T>>() || (unique && Rc::strong_count(entry) != 1) {
                return None;
            }
            table.remove(&id)
        })
        .ok_or(Invalid)?;
    erased.downcast::<RefCell<T>>().map_err(|_| Invalid)
}

pub fn take<T: 'static>(id: u64) -> Checked<T> {
    Rc::try_unwrap(remove::<T>(id, true)?)
        .map_err(|_| Invalid)
        .map(RefCell::into_inner)
}

pub fn release<T: 'static>(id: u64) -> Checked<()> {
    drop(remove::<T>(id, false)?);
    Ok(())
}

pub fn shared<T: 'static, R>(id: u64, f: impl FnOnce(&T) -> Checked<R>) -> Checked<R> {
    if let Ok(cell) = get::<T>(id) {
        let guard = cell.try_borrow().map_err(|_| Invalid)?;
        f(&guard)
    } else {
        let cell = get::<Arc<T>>(id)?;
        let guard = cell.try_borrow().map_err(|_| Invalid)?;
        f(&guard)
    }
}

pub fn exclusive<T: 'static, R>(id: u64, f: impl FnOnce(&mut T) -> Checked<R>) -> Checked<R> {
    let cell = get::<T>(id)?;
    let mut guard = cell.try_borrow_mut().map_err(|_| Invalid)?;
    f(&mut guard)
}

pub fn clone_arc<T: 'static>(id: u64) -> Checked<Arc<T>> {
    let cell = get::<Arc<T>>(id)?;
    Ok(Arc::clone(&*cell.try_borrow().map_err(|_| Invalid)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stale_wrong_thread_and_incompatible_borrows_are_rejected() {
        let id = insert(41u32);
        assert!(get::<i32>(id).is_err());
        assert!(release::<String>(id).is_err());
        std::thread::spawn(move || assert!(get::<u32>(id).is_err()))
            .join()
            .unwrap();
        exclusive::<u32, _>(id, |value| {
            assert!(shared::<u32, _>(id, |_| Ok(())).is_err());
            assert!(exclusive::<u32, _>(id, |_| Ok(())).is_err());
            *value += 1;
            Ok(())
        })
        .unwrap();
        assert_eq!(take::<u32>(id).unwrap(), 42);
        assert!(release::<u32>(id).is_err());
        assert!(get::<u32>(id).is_err());
    }

    #[test]
    fn dropping_an_object_can_reenter_the_registry() {
        struct Reenter;
        impl Drop for Reenter {
            fn drop(&mut self) {
                release::<i32>(insert(2)).unwrap()
            }
        }
        release::<Reenter>(insert(Reenter)).unwrap();
    }
}
