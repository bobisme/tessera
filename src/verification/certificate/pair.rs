use super::{Graph, Op, Value};

impl Graph {
    // Limit the size of the symbolic trees, including repeated binary edges.
    // The Lean checker expands DAGs and compares all pairs of guard terms.
    pub(super) fn pair_budget(&self) -> Result<(), String> {
        let mut sizes = vec![1usize];
        let mut total = 0;
        for node in &self.nodes {
            let mut size = 1 + sizes[node.source];
            if let Op::Binary(_, rhs) = node.op {
                size += sizes[rhs];
            }
            total += size;
            if total > 512 || sizes.len() > 32 {
                return Err("graph exceeds symbolic comparison budget".into());
            }
            sizes.push(size);
        }
        Ok(())
    }

    /// The kernel compares graph bodies. Require identical normalized
    /// contract sets in Rust before claiming equivalence of whole programs.
    pub fn pair_request(&self, other: &Graph) -> Result<String, String> {
        self.preserve(other)?;
        other.preserve(self)?;
        self.pair_budget()?;
        other.pair_budget()?;
        let mut data = self.graph_data();
        data.extend(other.graph_data());
        data.push(Value::from("pair"));
        Ok(Value::Array(data).to_string())
    }

    pub fn pair_certificate(&self, other: &Graph) -> Result<String, String> {
        self.pair_request(other)?;
        let a = self.proof_plan(false);
        let b = other.proof_plan(false);
        Ok(format!(
            "import StableTop\nopen StableTop\n\n\
             theorem tesseraProof0 (ops : Graph.Ops) (s : Graph.Store) :\n    \
             Graph.run ops [{}] 1 s [{}] =\n    Graph.run ops [{}] 1 s [{}] :=\n  \
             Graph.Pair.checked (l := [{}]) (r := [{}]) ops s rfl rfl rfl\n",
            a.fields, a.after, b.fields, b.after, a.before, b.before
        ))
    }
}
