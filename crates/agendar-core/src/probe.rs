use std::cell::Cell;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Work {
    pub index_loads: u64,
    pub reductions: u64,
    pub runtime_loads: u64,
    pub process_scans: u64,
}

impl Work {
    pub fn since(self, earlier: Work) -> Work {
        Work {
            index_loads: self.index_loads - earlier.index_loads,
            reductions: self.reductions - earlier.reductions,
            runtime_loads: self.runtime_loads - earlier.runtime_loads,
            process_scans: self.process_scans - earlier.process_scans,
        }
    }

    pub fn vault_reads(self) -> u64 {
        self.index_loads + self.reductions
    }
}

thread_local! {
    static WORK: Cell<Work> = const {
        Cell::new(Work {
            index_loads: 0,
            reductions: 0,
            runtime_loads: 0,
            process_scans: 0,
        })
    };
}

pub fn work() -> Work {
    WORK.with(Cell::get)
}

fn count(add: impl FnOnce(&mut Work)) {
    WORK.with(|cell| {
        let mut work = cell.get();
        add(&mut work);
        cell.set(work);
    });
}

pub(crate) fn index_load() {
    count(|work| work.index_loads += 1);
}

pub(crate) fn reduction() {
    count(|work| work.reductions += 1);
}

pub(crate) fn runtime_load() {
    count(|work| work.runtime_loads += 1);
}

pub(crate) fn process_scan() {
    count(|work| work.process_scans += 1);
}
