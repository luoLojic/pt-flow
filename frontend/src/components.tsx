import { Button, Empty, Result, Skeleton, Typography } from 'antd'
import { Plus } from 'lucide-react'
import type { ReactNode } from 'react'

const { Title, Text } = Typography

export function PageHeader({ title, description, action }: { title: string; description?: string; action?: ReactNode }) {
  return (
    <div className="page-header">
      <div>
        <Title level={2}>{title}</Title>
        {description && <Text type="secondary">{description}</Text>}
      </div>
      {action}
    </div>
  )
}

export function AddButton({ label, onClick, disabled }: { label: string; onClick: () => void; disabled?: boolean }) {
  return <Button type="primary" icon={<Plus size={16} />} onClick={onClick} disabled={disabled}>{label}</Button>
}

export function ConfigLoading() {
  return <div className="content-loading"><Skeleton active paragraph={{ rows: 6 }} /></div>
}

export function ConfigError() {
  return <Result status="warning" title="配置读取失败" subTitle="请检查服务日志后刷新页面" />
}

export function EmptyList({ description }: { description: string }) {
  return <div className="empty-list"><Empty image={Empty.PRESENTED_IMAGE_SIMPLE} description={description} /></div>
}

