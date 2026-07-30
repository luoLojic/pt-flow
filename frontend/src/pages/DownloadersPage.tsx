import { useState } from 'react'
import { useMutation, useQuery } from '@tanstack/react-query'
import { Alert, Button, Form, Input, InputNumber, Modal, Popconfirm, Select, Switch, Table, Tag, Tooltip, message } from 'antd'
import { Pencil, PlugZap, Trash2 } from 'lucide-react'
import { ApiError, api, type DownloaderConfig, type DownloaderKind } from '../api'
import { AddButton, ConfigError, ConfigLoading, EmptyList, PageHeader } from '../components'
import { useConfig, useSaveConfig } from '../config-hooks'
import { fromOptionalScaled, GB, MB, optionalScaled, createId, formatBytes } from '../config-utils'

type DownloaderForm = {
  name: string; kind: DownloaderKind; base_url: string; username: string; password: string; default_path: string
  free_space_threshold_gb: number; global_upload_limit_mbps?: number; global_download_limit_mbps?: number
  default_torrent_upload_limit_mbps?: number; default_torrent_download_limit_mbps?: number; enabled: boolean
}

const kindLabels = { qbittorrent: 'qBittorrent', transmission: 'Transmission（尚未实现）', rutorrent: 'ruTorrent（尚未实现）' }
const kindOptions = Object.entries(kindLabels).map(([value, label]) => ({ value, label, disabled: value !== 'qbittorrent' }))

export default function DownloadersPage() {
  const query = useConfig()
  const save = useSaveConfig()
  const [form] = Form.useForm<DownloaderForm>()
  const [editing, setEditing] = useState<DownloaderConfig | null>()
  const [testingId, setTestingId] = useState<string>()
  const statuses = useQuery({
    queryKey: ['downloader-statuses'],
    queryFn: api.downloaderStatuses,
    enabled: (query.data?.config.downloaders.length ?? 0) > 0,
    refetchInterval: 30_000,
  })
  const testConnection = useMutation({
    mutationFn: api.testDownloader,
    onMutate: setTestingId,
    onSuccess: (status) => message.success(`连接成功${status.version ? `，版本 ${status.version}` : ''}`),
    onError: (error: ApiError) => message.error(error.message),
    onSettled: () => { setTestingId(undefined); statuses.refetch() },
  })
  if (query.isLoading) return <ConfigLoading />
  if (query.isError || !query.data) return <ConfigError />
  const current = query.data

  const openEditor = (item?: DownloaderConfig) => {
    setEditing(item ?? null)
    form.setFieldsValue({
      name: item?.name ?? 'qBittorrent', kind: item?.kind ?? 'qbittorrent', base_url: item?.base_url ?? 'http://127.0.0.1:8080',
      username: item?.username ?? '', password: '', default_path: item?.default_path ?? '/downloads',
      free_space_threshold_gb: item ? Number((item.free_space_threshold_bytes / GB).toFixed(2)) : 280,
      global_upload_limit_mbps: fromOptionalScaled(item?.global_upload_limit_bytes_per_sec, MB),
      global_download_limit_mbps: fromOptionalScaled(item?.global_download_limit_bytes_per_sec, MB),
      default_torrent_upload_limit_mbps: fromOptionalScaled(item?.default_torrent_upload_limit_bytes_per_sec, MB),
      default_torrent_download_limit_mbps: fromOptionalScaled(item?.default_torrent_download_limit_bytes_per_sec, MB),
      enabled: item?.enabled ?? true,
    })
  }
  const closeEditor = () => { setEditing(undefined); form.resetFields() }
  const submit = (values: DownloaderForm) => {
    const id = editing?.id ?? createId('downloader')
    const item: DownloaderConfig = {
      id, name: values.name.trim(), kind: values.kind, base_url: values.base_url.trim().replace(/\/$/, ''), username: values.username.trim(), password: values.password ?? '',
      default_path: values.default_path.trim(), free_space_threshold_bytes: Math.round(values.free_space_threshold_gb * GB),
      global_upload_limit_bytes_per_sec: optionalScaled(values.global_upload_limit_mbps, MB), global_download_limit_bytes_per_sec: optionalScaled(values.global_download_limit_mbps, MB),
      default_torrent_upload_limit_bytes_per_sec: optionalScaled(values.default_torrent_upload_limit_mbps, MB), default_torrent_download_limit_bytes_per_sec: optionalScaled(values.default_torrent_download_limit_mbps, MB), enabled: values.enabled,
    }
    const downloaders = editing ? current.config.downloaders.map((saved) => saved.id === id ? item : saved) : [...current.config.downloaders, item]
    save.mutate({ current, config: { ...current.config, downloaders } }, { onSuccess: closeEditor })
  }
  const remove = (item: DownloaderConfig) => {
    if (current.config.download_rules.some((rule) => rule.downloader_id === item.id) || current.config.deletion_policies.some((policy) => policy.downloader_id === item.id)) {
      message.error('该下载器仍被规则或删除策略引用')
      return
    }
    save.mutate({ current, config: { ...current.config, downloaders: current.config.downloaders.filter((saved) => saved.id !== item.id) } })
  }
  const statusFor = (id: string) => statuses.data?.find((status) => status.id === id)

  return (
    <>
      <PageHeader title="下载器" description="每个实例独立使用路径、阈值和限速" action={<AddButton label="添加下载器" onClick={() => openEditor()} />} />
      {current.config.downloaders.length === 0 ? <EmptyList description="尚未添加下载器" /> : <Table rowKey="id" dataSource={current.config.downloaders} pagination={false} scroll={{ x: 1280 }} columns={[
        { title: '名称', dataIndex: 'name', width: 170 }, { title: '类型', dataIndex: 'kind', width: 140, render: (value: DownloaderKind) => kindLabels[value] },
        { title: '地址', dataIndex: 'base_url', width: 240, ellipsis: true },
        { title: '上传量', width: 120, render: (_, item) => formatBytes(statusFor(item.id)?.uploaded_bytes) },
        { title: '剩余硬盘', width: 125, render: (_, item) => formatBytes(statusFor(item.id)?.free_space_bytes) },
        { title: '空间阈值', dataIndex: 'free_space_threshold_bytes', width: 130, render: (value: number) => `${(value / GB).toFixed(2)} GB` },
        { title: '状态', width: 110, render: (_, item) => { const status = statusFor(item.id); if (!item.enabled) return <Tag>停用</Tag>; if (!status && statuses.isLoading) return <Tag color="processing">检测中</Tag>; return status?.connected ? <Tooltip title={status.version ? `qBittorrent ${status.version}` : undefined}><Tag color="success">已连接</Tag></Tooltip> : <Tooltip title={status?.error ?? '尚未检测'}><Tag color="error">连接失败</Tag></Tooltip> } },
        { title: '操作', width: 140, fixed: 'right', render: (_, item) => <div className="row-actions"><Tooltip title="测试连接"><Button type="text" icon={<PlugZap size={16} />} loading={testConnection.isPending && testingId === item.id} onClick={() => testConnection.mutate(item.id)} /></Tooltip><Tooltip title="编辑"><Button type="text" icon={<Pencil size={16} />} onClick={() => openEditor(item)} /></Tooltip><Popconfirm title="删除这个下载器？" onConfirm={() => remove(item)}><Tooltip title="删除"><Button type="text" danger icon={<Trash2 size={16} />} /></Tooltip></Popconfirm></div> },
      ]} />}
      <Modal width={720} title={editing ? '编辑下载器' : '添加下载器'} open={editing !== undefined} onCancel={closeEditor} onOk={() => form.submit()} confirmLoading={save.isPending} destroyOnHidden>
        <Form form={form} layout="vertical" requiredMark={false} onFinish={submit}>
          <div className="form-grid"><Form.Item name="name" label="名称" rules={[{ required: true, whitespace: true }]}><Input /></Form.Item><Form.Item name="kind" label="类型" rules={[{ required: true }]}><Select options={kindOptions} /></Form.Item></div>
          <Form.Item name="base_url" label="服务地址" rules={[{ required: true }, { type: 'url' }]}><Input /></Form.Item>
          <div className="form-grid"><Form.Item name="username" label="用户名"><Input autoComplete="off" /></Form.Item><Form.Item name="password" label="密码" rules={editing ? [] : [{ required: true }]}><Input.Password autoComplete="new-password" placeholder={editing && current.saved_secrets.includes(`/downloaders/${editing.id}/password`) ? '已保存' : undefined} /></Form.Item></div>
          <div className="form-grid"><Form.Item name="default_path" label="默认下载路径" rules={[{ required: true, whitespace: true }]}><Input /></Form.Item><Form.Item name="free_space_threshold_gb" label="剩余空间阈值" rules={[{ required: true }]}><InputNumber min={0.01} precision={2} addonAfter="GB" className="full-input" /></Form.Item></div>
          <Alert className="form-alert" type="warning" showIcon message="空间与限速注意事项" description="qBittorrent 返回的剩余空间对应其默认保存路径。请确保下载器默认路径及各规则的保存路径位于同一文件系统；全局限速会影响该下载器中的全部任务。" />
          <div className="form-grid"><Form.Item name="global_upload_limit_mbps" label="全局上传限速"><InputNumber min={0} precision={2} addonAfter="MB/s" className="full-input" /></Form.Item><Form.Item name="global_download_limit_mbps" label="全局下载限速"><InputNumber min={0} precision={2} addonAfter="MB/s" className="full-input" /></Form.Item></div>
          <div className="form-grid"><Form.Item name="default_torrent_upload_limit_mbps" label="单种上传限速"><InputNumber min={0} precision={2} addonAfter="MB/s" className="full-input" /></Form.Item><Form.Item name="default_torrent_download_limit_mbps" label="单种下载限速"><InputNumber min={0} precision={2} addonAfter="MB/s" className="full-input" /></Form.Item></div>
          <Form.Item name="enabled" label="启用实例" valuePropName="checked"><Switch /></Form.Item>
        </Form>
      </Modal>
    </>
  )
}
