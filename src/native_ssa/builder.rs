use super::{check, *};

impl Module {
    pub(crate) fn declare(
        &mut self,
        name: impl Into<String>,
        signature: Signature,
    ) -> Result<FunctionId, Error> {
        check::types(
            signature.params.iter().chain(&signature.results).copied(),
            Location::default(),
        )?;
        let name = name.into();
        if let Some(previous) = self.functions.iter().position(|f| f.name == name) {
            return Err(Location::default().error(Problem::DuplicateFunction(FunctionId(previous))));
        }
        let id = FunctionId(self.functions.len());
        self.functions.push(Function {
            name,
            signature,
            body: None,
        });
        Ok(id)
    }

    pub(crate) fn add_origin(&mut self, origin: Origin) -> OriginId {
        let id = OriginId(self.origins.len());
        self.origins.push(origin);
        id
    }

    pub(crate) fn add_failure_site(&mut self, site: FailureSite) -> Result<SiteId, Error> {
        check::origin(self, site.origin, Location::default())?;
        let id = SiteId(self.failure_sites.len());
        self.failure_sites.push(site);
        Ok(id)
    }

    /// Set a body atomically. If the callback or local checks fail, the
    /// declaration remains available for a retry. Run `verify` on the
    /// completed module before passing it to a backend.
    pub(crate) fn define(
        &mut self,
        function: FunctionId,
        metadata: Metadata,
        build: impl FnOnce(&mut Builder<'_>) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let location = Location::function(function);
        let declaration = self
            .functions
            .get(function.0)
            .ok_or_else(|| location.error(Problem::MissingFunction(function)))?;
        if declaration.body.is_some() {
            return Err(location.error(Problem::AlreadyDefined));
        }
        let mut builder = Builder {
            module: self,
            function,
            body: Body::default(),
            definitions: Default::default(),
            redirect: None,
        };
        builder.block(&declaration.signature.params, metadata)?;
        build(&mut builder)?;
        for (index, block) in builder.body.blocks.iter().enumerate() {
            if block.exit.is_none() {
                return Err(
                    Location::block(BlockId(function, index)).error(Problem::MissingTerminator)
                );
            }
        }
        let body = builder.body;
        self.functions[function.0].body = Some(body);
        Ok(())
    }
}

pub(crate) struct Builder<'a> {
    module: &'a Module,
    function: FunctionId,
    body: Body,
    /// The instruction that defines each value; block parameters have none.
    definitions: std::collections::BTreeMap<ValueId, (usize, usize)>,
    redirect: Option<BlockId>,
}

impl Builder<'_> {
    /// Let the checks that follow leave for this block instead of failing.
    pub(crate) fn redirect(&mut self, block: Option<BlockId>) {
        self.redirect = block;
    }

    /// The block to leave for when a check fails, if not a failure.
    pub(crate) fn redirected(&self) -> Option<BlockId> {
        self.redirect
    }

    /// The instruction that defines a value, and its results.
    pub(crate) fn definition(&self, value: ValueId) -> Option<(&Op, &[ValueId])> {
        let &(block, at) = self.definitions.get(&value)?;
        let instruction = &self.body.blocks[block].instructions[at];
        Some((&instruction.op, &instruction.results))
    }

    pub(crate) fn ty(&self, value: ValueId) -> Type {
        self.body.value_types[value.1]
    }

    pub(crate) fn entry(&self) -> BlockId {
        BlockId(self.function, 0)
    }

    pub(crate) fn params(&self, block: BlockId) -> Result<&[ValueId], Error> {
        Ok(&self.get_block(block)?.params)
    }

    pub(crate) fn block(&mut self, params: &[Type], metadata: Metadata) -> Result<BlockId, Error> {
        let id = BlockId(self.function, self.body.blocks.len());
        check::types(params.iter().copied(), Location::block(id))?;
        check::origin(self.module, metadata.origin, Location::block(id))?;
        let params = self.values(params);
        self.body.blocks.push(Block {
            params,
            instructions: Vec::new(),
            exit: None,
            metadata,
        });
        Ok(id)
    }

    /// Give parameters to a block that was created without any.
    pub(crate) fn set_params(&mut self, block: BlockId, params: &[Type]) -> Result<(), Error> {
        check::types(params.iter().copied(), Location::block(block))?;
        assert!(self.get_block(block)?.params.is_empty());
        self.body.blocks[block.1].params = self.values(params);
        Ok(())
    }

    pub(crate) fn emit(
        &mut self,
        block: BlockId,
        op: Op,
        metadata: Metadata,
    ) -> Result<Vec<ValueId>, Error> {
        let index = self.get_block(block)?.instructions.len();
        let location = Location::instruction(block, index);
        self.require_open(block, location)?;
        check::origin(self.module, metadata.origin, location)?;
        let types = self.local_check(location).operation(&op)?;
        let results = self.values(&types);
        let at = self.body.blocks[block.1].instructions.len();
        self.definitions
            .extend(results.iter().map(|&value| (value, (block.1, at))));
        self.body.blocks[block.1].instructions.push(Instruction {
            op,
            results: results.clone(),
            metadata,
        });
        Ok(results)
    }

    pub(crate) fn terminate(
        &mut self,
        block: BlockId,
        term: Terminator,
        metadata: Metadata,
    ) -> Result<(), Error> {
        let location = Location::block(block);
        self.require_open(block, location)?;
        check::origin(self.module, metadata.origin, location)?;
        self.local_check(location).terminator(&term)?;
        self.body.blocks[block.1].exit = Some(Exit { term, metadata });
        Ok(())
    }

    fn get_block(&self, id: BlockId) -> Result<&Block, Error> {
        self.body
            .blocks
            .get(id.1)
            .filter(|_| id.0 == self.function)
            .ok_or_else(|| Location::function(self.function).error(Problem::MissingBlock(id)))
    }

    fn require_open(&self, block: BlockId, location: Location) -> Result<(), Error> {
        if self.get_block(block)?.exit.is_some() {
            Err(location.error(Problem::AfterTerminator))
        } else {
            Ok(())
        }
    }

    fn values(&mut self, types: &[Type]) -> Vec<ValueId> {
        let start = self.body.value_types.len();
        self.body.value_types.extend_from_slice(types);
        (start..self.body.value_types.len())
            .map(|index| ValueId(self.function, index))
            .collect()
    }

    fn local_check(
        &self,
        location: Location,
    ) -> check::Check<'_, impl Fn(ValueId) -> Result<(), Error>> {
        check::Check {
            module: self.module,
            body: &self.body,
            location,
            use_value: |_| Ok(()),
        }
    }
}
