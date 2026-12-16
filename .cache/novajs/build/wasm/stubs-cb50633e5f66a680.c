extern void nova_wasm_unsupported(const char *);
void nova_tensor_dispose(void * a0) { nova_wasm_unsupported("nova_tensor_dispose is not available on the wasm32 target"); }
void * nova_tensor_to(void * a0, void * a1) { nova_wasm_unsupported("nova_tensor_to is not available on the wasm32 target"); return (void *)0; }
void * nova_tensor_device(void * a0) { nova_wasm_unsupported("nova_tensor_device is not available on the wasm32 target"); return (void *)0; }
void * nova_device_new(int a0, long long a1) { nova_wasm_unsupported("nova_device_new is not available on the wasm32 target"); return (void *)0; }
long long nova_device_count(void * a0) { nova_wasm_unsupported("nova_device_count is not available on the wasm32 target"); return (long long)0; }
_Bool nova_device_available(void * a0) { nova_wasm_unsupported("nova_device_available is not available on the wasm32 target"); return (_Bool)0; }
void * nova_device_info(void) { nova_wasm_unsupported("nova_device_info is not available on the wasm32 target"); return (void *)0; }
void * nova_device_name(void * a0) { nova_wasm_unsupported("nova_device_name is not available on the wasm32 target"); return (void *)0; }
void * nova_fs_open(void * a0) { nova_wasm_unsupported("nova_fs_open is not available on the wasm32 target"); return (void *)0; }
void * nova_file_read(void * a0) { nova_wasm_unsupported("nova_file_read is not available on the wasm32 target"); return (void *)0; }
void * nova_file_write(void * a0, void * a1) { nova_wasm_unsupported("nova_file_write is not available on the wasm32 target"); return (void *)0; }
void nova_file_close(void * a0) { nova_wasm_unsupported("nova_file_close is not available on the wasm32 target"); }
void * nova_file_error(void * a0) { nova_wasm_unsupported("nova_file_error is not available on the wasm32 target"); return (void *)0; }
void * nova_chan_new(long long a0) { nova_wasm_unsupported("nova_chan_new is not available on the wasm32 target"); return (void *)0; }
void nova_chan_send(void * a0, long long a1) { nova_wasm_unsupported("nova_chan_send is not available on the wasm32 target"); }
long long nova_chan_recv(void * a0) { nova_wasm_unsupported("nova_chan_recv is not available on the wasm32 target"); return (long long)0; }
long long nova_chan_recv2(void * a0, void * a1) { nova_wasm_unsupported("nova_chan_recv2 is not available on the wasm32 target"); return (long long)0; }
void nova_chan_close(void * a0) { nova_wasm_unsupported("nova_chan_close is not available on the wasm32 target"); }
long long nova_chan_len(void * a0) { nova_wasm_unsupported("nova_chan_len is not available on the wasm32 target"); return (long long)0; }
void nova_spawn(void * a0) { nova_wasm_unsupported("nova_spawn is not available on the wasm32 target"); }
void nova_sync(void) { nova_wasm_unsupported("nova_sync is not available on the wasm32 target"); }
long long nova_group_begin(void) { nova_wasm_unsupported("nova_group_begin is not available on the wasm32 target"); return (long long)0; }
void nova_group_end(long long a0) { nova_wasm_unsupported("nova_group_end is not available on the wasm32 target"); }
void * nova_future_spawn(void * a0, void * a1, long long a2) { nova_wasm_unsupported("nova_future_spawn is not available on the wasm32 target"); return (void *)0; }
void * nova_future_await(void * a0) { nova_wasm_unsupported("nova_future_await is not available on the wasm32 target"); return (void *)0; }
void nova_sleep_ms(long long a0) { nova_wasm_unsupported("nova_sleep_ms is not available on the wasm32 target"); }
void * nova_fs_read(void * a0, void * a1) { nova_wasm_unsupported("nova_fs_read is not available on the wasm32 target"); return (void *)0; }
void * nova_fs_write(void * a0, void * a1) { nova_wasm_unsupported("nova_fs_write is not available on the wasm32 target"); return (void *)0; }
_Bool nova_fs_exists(void * a0) { nova_wasm_unsupported("nova_fs_exists is not available on the wasm32 target"); return (_Bool)0; }
void * nova_tensor_random(void * a0) { nova_wasm_unsupported("nova_tensor_random is not available on the wasm32 target"); return (void *)0; }
void * nova_tensor_randn(void * a0) { nova_wasm_unsupported("nova_tensor_randn is not available on the wasm32 target"); return (void *)0; }
void * nova_tensor_zeros(void * a0) { nova_wasm_unsupported("nova_tensor_zeros is not available on the wasm32 target"); return (void *)0; }
void * nova_tensor_ones(void * a0) { nova_wasm_unsupported("nova_tensor_ones is not available on the wasm32 target"); return (void *)0; }
void * nova_tensor_full(double a0, void * a1) { nova_wasm_unsupported("nova_tensor_full is not available on the wasm32 target"); return (void *)0; }
void * nova_tensor_from(void * a0, void * a1) { nova_wasm_unsupported("nova_tensor_from is not available on the wasm32 target"); return (void *)0; }
void * nova_tensor_arange(long long a0) { nova_wasm_unsupported("nova_tensor_arange is not available on the wasm32 target"); return (void *)0; }
void * nova_tensor_eye(long long a0) { nova_wasm_unsupported("nova_tensor_eye is not available on the wasm32 target"); return (void *)0; }
void * nova_tensor_binop(void * a0, void * a1, int a2) { nova_wasm_unsupported("nova_tensor_binop is not available on the wasm32 target"); return (void *)0; }
void * nova_tensor_scalar(void * a0, double a1, int a2, int a3) { nova_wasm_unsupported("nova_tensor_scalar is not available on the wasm32 target"); return (void *)0; }
void * nova_tensor_matmul(void * a0, void * a1) { nova_wasm_unsupported("nova_tensor_matmul is not available on the wasm32 target"); return (void *)0; }
void * nova_tensor_unary(void * a0, int a1) { nova_wasm_unsupported("nova_tensor_unary is not available on the wasm32 target"); return (void *)0; }
double nova_tensor_reduce(void * a0, int a1) { nova_wasm_unsupported("nova_tensor_reduce is not available on the wasm32 target"); return (double)0; }
double nova_tensor_dot(void * a0, void * a1) { nova_wasm_unsupported("nova_tensor_dot is not available on the wasm32 target"); return (double)0; }
long long nova_tensor_argmax(void * a0) { nova_wasm_unsupported("nova_tensor_argmax is not available on the wasm32 target"); return (long long)0; }
void * nova_tensor_to_array(void * a0) { nova_wasm_unsupported("nova_tensor_to_array is not available on the wasm32 target"); return (void *)0; }
void * nova_tensor_reshape(void * a0, void * a1) { nova_wasm_unsupported("nova_tensor_reshape is not available on the wasm32 target"); return (void *)0; }
double nova_tensor_get(void * a0, void * a1) { nova_wasm_unsupported("nova_tensor_get is not available on the wasm32 target"); return (double)0; }
void nova_tensor_set(void * a0, double a1, void * a2) { nova_wasm_unsupported("nova_tensor_set is not available on the wasm32 target"); }
void * nova_tensor_shape(void * a0) { nova_wasm_unsupported("nova_tensor_shape is not available on the wasm32 target"); return (void *)0; }
long long nova_tensor_rank(void * a0) { nova_wasm_unsupported("nova_tensor_rank is not available on the wasm32 target"); return (long long)0; }
long long nova_tensor_size(void * a0) { nova_wasm_unsupported("nova_tensor_size is not available on the wasm32 target"); return (long long)0; }
void * nova_tensor_map(void * a0, void * a1, int a2) { nova_wasm_unsupported("nova_tensor_map is not available on the wasm32 target"); return (void *)0; }
void * nova_tensor_tostr(void * a0) { nova_wasm_unsupported("nova_tensor_tostr is not available on the wasm32 target"); return (void *)0; }
void * nova_tensor_json(void * a0) { nova_wasm_unsupported("nova_tensor_json is not available on the wasm32 target"); return (void *)0; }
void * nova_http_server(void) { nova_wasm_unsupported("nova_http_server is not available on the wasm32 target"); return (void *)0; }
void nova_http_route(void * a0, void * a1, void * a2, void * a3) { nova_wasm_unsupported("nova_http_route is not available on the wasm32 target"); }
void nova_http_use(void * a0, void * a1) { nova_wasm_unsupported("nova_http_use is not available on the wasm32 target"); }
void nova_http_listen(void * a0, long long a1) { nova_wasm_unsupported("nova_http_listen is not available on the wasm32 target"); }
void * nova_http_req_field(void * a0, int a1) { nova_wasm_unsupported("nova_http_req_field is not available on the wasm32 target"); return (void *)0; }
void * nova_http_req_query(void * a0, void * a1) { nova_wasm_unsupported("nova_http_req_query is not available on the wasm32 target"); return (void *)0; }
void * nova_http_req_header(void * a0, void * a1) { nova_wasm_unsupported("nova_http_req_header is not available on the wasm32 target"); return (void *)0; }
void * nova_http_req_param(void * a0, void * a1) { nova_wasm_unsupported("nova_http_req_param is not available on the wasm32 target"); return (void *)0; }
void nova_http_res_send(void * a0, void * a1) { nova_wasm_unsupported("nova_http_res_send is not available on the wasm32 target"); }
void nova_http_res_json(void * a0, void * a1) { nova_wasm_unsupported("nova_http_res_json is not available on the wasm32 target"); }
void nova_http_res_status(void * a0, long long a1) { nova_wasm_unsupported("nova_http_res_status is not available on the wasm32 target"); }
void nova_http_res_header(void * a0, void * a1, void * a2) { nova_wasm_unsupported("nova_http_res_header is not available on the wasm32 target"); }
