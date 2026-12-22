# Bugs examined: pandas, keras, tornado

## pandas

- pandas-1: accepted (`is_string_dtype`)
- pandas-2: accepted (`_AtIndexer._convert_key`, `_ScalarAccessIndexer.__setitem__`)
- pandas-3: `library`. `Series.to_period` and `to_timestamp` need pandas' calendar periods and frequencies.
- pandas-4: `size`. `Index._join_multi` is 77 lines before the MultiIndex joins it calls.
- pandas-5: `size`. The same function and fix as pandas-4.
- pandas-6: `size`. `get_grouper` is 218 lines.
- pandas-7: `size`. `Index._get_nearest_indexer` is 21 lines, but `get_indexer`, `_get_fill_indexer`, its fallback and the tolerance filter add about 110, before the compiled pad and backfill loops.
- pandas-8: `size`. `Block.replace` is 91 lines before its helpers.
- pandas-9: accepted (`Categorical.__contains__`, `CategoricalIndex.__contains__`)

Three accepted, so the walk moves to keras.

## keras

- keras-1: `library`. Tensor variables, graph updates and random initializers of TensorFlow and Theano.
- keras-2: accepted (`in_top_k`, NumPy backend)
- keras-3: `size`. `_clone_functional_model` is 150 lines.
- keras-4: `library`. `TFOptimizer.get_updates` calls TensorFlow's optimizer.
- keras-5: `effects`. `get_file` downloads and unpacks files.
- keras-6: accepted (`weighted_masked_objective`)
- keras-7: `library`. `KerasRegressor.predict` runs a Keras model and removes the last axis.
- keras-8: `size`. `Network.from_config` is 155 lines.
- keras-9: accepted (`process_list_block`)

## tornado

Not examined. The walk stops at six accepted.

## Counts

18 examined: 6 accepted, 7 `size`, 4 `library`, 1 `effects`, 0 `language`.
